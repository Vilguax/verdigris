use aes::Aes128;
use cfb8::cipher::KeyIvInit;
use getrandom::SysRng;
use rsa::traits::PublicKeyParts;
use rsa::{Pkcs1v15Encrypt, PrivateKey, PublicKey};
use sha1::{Digest, Sha1};

use crate::error::ProtocolError;
use crate::primitives::write_string;
use crate::varint::{read_var_int, write_var_int};

pub const CHALLENGE_LEN: usize = 4;
pub const SHARED_SECRET_LEN: usize = 16;
pub const SEALED_FIELD_LEN: usize = 128;
const KEY_BITS: usize = SEALED_FIELD_LEN * 8;
const DER_PREFIX: [u8; 29] = [
    0x30, 0x81, 0x9f, 0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01,
    0x05, 0x00, 0x03, 0x81, 0x8d, 0x00, 0x30, 0x81, 0x89, 0x02, 0x81, 0x81, 0x00,
];
const DER_EXPONENT: [u8; 5] = [0x02, 0x03, 0x01, 0x00, 0x01];

#[derive(Clone, PartialEq, Eq)]
pub struct SharedSecret([u8; SHARED_SECRET_LEN]);

impl SharedSecret {
    pub fn new(bytes: [u8; SHARED_SECRET_LEN]) -> Self {
        SharedSecret(bytes)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct EncryptionResponse {
    pub secret: Vec<u8>,
    pub challenge: Vec<u8>,
}

impl core::fmt::Debug for EncryptionResponse {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("EncryptionResponse(masqué)")
    }
}

fn take_sealed_field(cursor: &mut &[u8]) -> Result<Vec<u8>, ProtocolError> {
    let (len, header) = read_var_int(cursor)?.ok_or(ProtocolError::UnexpectedEof)?;
    let len = usize::try_from(len).map_err(|_| ProtocolError::PrefixedArrayLengthNegative)?;
    if len > SEALED_FIELD_LEN {
        return Err(ProtocolError::PrefixedArrayTooLong);
    }
    let field = cursor
        .get(header..header + len)
        .ok_or(ProtocolError::UnexpectedEof)?
        .to_vec();
    *cursor = &cursor[header + len..];
    Ok(field)
}

pub fn decode_encryption_response(body: &[u8]) -> Result<EncryptionResponse, ProtocolError> {
    let mut cursor = body;
    let secret = take_sealed_field(&mut cursor)?;
    let challenge = take_sealed_field(&mut cursor)?;
    if !cursor.is_empty() {
        return Err(ProtocolError::TrailingBytes);
    }
    Ok(EncryptionResponse { secret, challenge })
}

pub fn encryption_request_payload(
    public_der: &[u8],
    challenge: &[u8; CHALLENGE_LEN],
    should_authenticate: bool,
) -> Vec<u8> {
    let mut payload = Vec::with_capacity(public_der.len() + 9);
    write_string("", &mut payload);
    write_var_int(public_der.len() as i32, &mut payload);
    payload.extend_from_slice(public_der);
    write_var_int(CHALLENGE_LEN as i32, &mut payload);
    payload.extend_from_slice(challenge);
    payload.push(u8::from(should_authenticate));
    payload
}

pub fn random_challenge() -> Result<[u8; CHALLENGE_LEN], getrandom::Error> {
    let mut challenge = [0; CHALLENGE_LEN];
    getrandom::fill(&mut challenge)?;
    Ok(challenge)
}

fn same_bytes(left: &[u8], right: &[u8]) -> bool {
    let gap = left
        .iter()
        .zip(right)
        .fold(0u8, |gap, (a, b)| core::hint::black_box(gap | (a ^ b)));
    left.len() == right.len() && gap == 0
}

fn export_der(key: &PublicKey) -> Vec<u8> {
    let modulus = key.n_bytes();
    [&DER_PREFIX[..], &modulus, &DER_EXPONENT].concat()
}

pub struct ServerKey {
    private: PrivateKey,
    public_der: Vec<u8>,
}

impl ServerKey {
    pub fn generate() -> Result<Self, rsa::Error> {
        let private = PrivateKey::new(&mut SysRng, KEY_BITS)?;
        let public_der = export_der(private.as_public_key());
        Ok(ServerKey {
            private,
            public_der,
        })
    }

    pub fn public_der(&self) -> &[u8] {
        &self.public_der
    }

    fn unseal(&self, field: &[u8]) -> Option<Vec<u8>> {
        self.private
            .decrypt_blinded(&mut SysRng, Pkcs1v15Encrypt, field)
            .ok()
    }

    pub fn open(
        &self,
        response: &EncryptionResponse,
        challenge: &[u8; CHALLENGE_LEN],
    ) -> Option<SharedSecret> {
        let secret = self.unseal(&response.secret);
        let answer = self.unseal(&response.challenge);
        let secret = <[u8; SHARED_SECRET_LEN]>::try_from(secret?).ok()?;
        same_bytes(&answer?, challenge).then_some(SharedSecret(secret))
    }

    pub fn server_hash(&self, secret: &SharedSecret) -> String {
        server_hash("", &secret.0, &self.public_der)
    }
}

pub struct StreamCiphers {
    sealing: cfb8::Encryptor<Aes128>,
    opening: cfb8::Decryptor<Aes128>,
}

impl StreamCiphers {
    pub fn new(secret: &SharedSecret) -> Self {
        let key = &secret.0.into();
        StreamCiphers {
            sealing: cfb8::Encryptor::new(key, key),
            opening: cfb8::Decryptor::new(key, key),
        }
    }

    pub fn encrypt(&mut self, bytes: &mut [u8]) {
        self.sealing.encrypt(bytes);
    }

    pub fn decrypt(&mut self, bytes: &mut [u8]) {
        self.opening.decrypt(bytes);
    }
}

pub fn server_hash(server_id: &str, secret: &[u8], public_der: &[u8]) -> String {
    let mut hasher = Sha1::new();
    hasher.update(server_id.as_bytes());
    hasher.update(secret);
    hasher.update(public_der);
    let mut digest: [u8; 20] = hasher.finalize().into();
    let negative = digest[0] & 0x80 != 0;
    if negative {
        let mut carry = true;
        for byte in digest.iter_mut().rev() {
            (*byte, carry) = (!*byte).overflowing_add(u8::from(carry));
        }
    }
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    let sign = if negative { "-" } else { "" };
    match hex.trim_start_matches('0') {
        "" => "0".to_owned(),
        magnitude => format!("{sign}{magnitude}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::BoxedUint;

    const FIXTURE_DER: &str = "30819f300d06092a864886f70d010101050003818d0030818902818100ad9b5251037b7cdc69c89943c7ee8d9e2184563746aba17e3683dd0c6f214f61d711c748e647dab16a5d1422b7cd2e11e7131363cc2adfc44061f8ab31967dd1f72f62ec8345cd8b9fd73c94f008b80b57481e8c948566379900ee4c3bd9b42bd0359942f1cc2b87efb5ef13cb134e651dd9b8d468ad70c6252c2b8524f1578b0203010001";

    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
            .collect()
    }

    fn counting_secret() -> SharedSecret {
        SharedSecret::new(core::array::from_fn(|index| index as u8))
    }

    fn sealed(key: &ServerKey, message: &[u8]) -> Vec<u8> {
        key.private
            .as_public_key()
            .encrypt(&mut SysRng, Pkcs1v15Encrypt, message)
            .unwrap()
    }

    #[test]
    fn cfb8_matches_the_nist_vector() {
        let key = bytes("2b7e151628aed2a6abf7158809cf4f3c");
        let key: [u8; 16] = key.try_into().unwrap();
        let start: [u8; 16] = core::array::from_fn(|index| index as u8);
        let mut text = bytes("6bc1bee22e409f96e93d7e117393172aae2d");
        cfb8::Encryptor::<Aes128>::new(&key.into(), &start.into()).encrypt(&mut text);
        assert_eq!(text, bytes("3b79424c9c0dd436bace9e0ed4586a4f32b9"));
    }

    #[test]
    fn cfb8_is_one_stream_whatever_the_cuts() {
        let expected = bytes("5cf3f615ae554b7be1f95713e5d3");
        let mut whole = b"Verdigris 26.3".to_vec();
        StreamCiphers::new(&counting_secret()).encrypt(&mut whole);
        assert_eq!(whole, expected);

        for cut in 0..=expected.len() {
            let mut ciphers = StreamCiphers::new(&counting_secret());
            let mut text = b"Verdigris 26.3".to_vec();
            let (head, tail) = text.split_at_mut(cut);
            ciphers.encrypt(head);
            ciphers.encrypt(tail);
            assert_eq!(text, expected, "coupe à {cut}");
            let (head, tail) = text.split_at_mut(expected.len() - cut);
            ciphers.decrypt(head);
            ciphers.decrypt(tail);
            assert_eq!(text, b"Verdigris 26.3", "coupe à {cut}");
        }
    }

    #[test]
    fn server_hash_matches_the_reference_vectors() {
        for (name, expected) in [
            ("Notch", "4ed1f46bbe04bc756bcb17c0c7ce3e4632f06a48"),
            ("jeb_", "-7c9d5b0044c130109a5d7b5fb5c317c02b4e28c1"),
            ("simon", "88e16a1019277b15d58faf0541e11910eb756f6"),
        ] {
            assert_eq!(server_hash(name, &[], &[]), expected);
        }
        assert_eq!(
            server_hash("", &counting_secret().0, &bytes(FIXTURE_DER)),
            "-13eec2b23f043209c5083989e06ff1b82b197ba"
        );
    }

    #[test]
    fn public_key_is_exported_as_the_vanilla_der() {
        let der = bytes(FIXTURE_DER);
        assert_eq!(der.len(), 162);
        let modulus = BoxedUint::from_be_slice(&der[29..157], 1024).unwrap();
        let key = PublicKey::new(modulus, BoxedUint::from(65537u32)).unwrap();
        assert_eq!(export_der(&key), der);

        let own = ServerKey::generate().unwrap();
        assert_eq!(own.public_der().len(), 162);
        assert!(own.public_der().starts_with(&DER_PREFIX));
        assert!(own.public_der().ends_with(&DER_EXPONENT));
        let other = ServerKey::generate().unwrap();
        assert_ne!(own.public_der(), other.public_der());
    }

    #[test]
    fn encryption_request_matches_the_captured_layout() {
        let der = bytes(FIXTURE_DER);
        let payload = encryption_request_payload(&der, &[0x87, 0xc9, 0xd8, 0x90], true);
        assert_eq!(payload.len(), 171);
        let mut expected = vec![0x00, 0xa2, 0x01];
        expected.extend_from_slice(&der);
        expected.extend_from_slice(&[0x04, 0x87, 0xc9, 0xd8, 0x90, 0x01]);
        assert_eq!(payload, expected);
        assert_eq!(encryption_request_payload(&der, &[0; 4], false)[170], 0);
    }

    #[test]
    fn encryption_response_is_bounded_and_exact() {
        let mut body = Vec::new();
        for value in [7u8, 9] {
            write_var_int(128, &mut body);
            body.extend_from_slice(&[value; 128]);
        }
        let response = decode_encryption_response(&body).unwrap();
        assert_eq!(response.secret, [7; 128]);
        assert_eq!(response.challenge, [9; 128]);
        assert_eq!(format!("{response:?}"), "EncryptionResponse(masqué)");

        for cut in 0..body.len() {
            assert!(decode_encryption_response(&body[..cut]).is_err());
        }
        body.push(0);
        assert_eq!(
            decode_encryption_response(&body),
            Err(ProtocolError::TrailingBytes)
        );
        let mut long = Vec::new();
        write_var_int(129, &mut long);
        long.extend_from_slice(&[0; 129]);
        assert_eq!(
            decode_encryption_response(&long),
            Err(ProtocolError::PrefixedArrayTooLong)
        );
        let mut negative = Vec::new();
        write_var_int(-1, &mut negative);
        assert_eq!(
            decode_encryption_response(&negative),
            Err(ProtocolError::PrefixedArrayLengthNegative)
        );
    }

    #[test]
    fn only_the_exact_challenge_and_a_full_secret_open_the_session() {
        let key = ServerKey::generate().unwrap();
        let challenge = random_challenge().unwrap();
        let secret = counting_secret();
        let answer = |secret: &[u8], challenge: &[u8]| EncryptionResponse {
            secret: sealed(&key, secret),
            challenge: sealed(&key, challenge),
        };
        let opened = key.open(&answer(&secret.0, &challenge), &challenge);
        assert!(opened == Some(secret.clone()));

        let mut wrong = challenge;
        wrong[3] ^= 1;
        assert!(key.open(&answer(&secret.0, &wrong), &challenge).is_none());
        for challenge_len in [0, 3, 5] {
            let short = answer(&secret.0, &vec![0; challenge_len]);
            assert!(key.open(&short, &[0; 4]).is_none());
        }
        for secret_len in [0, 15, 17, 32, 117] {
            let sized = answer(&vec![1; secret_len], &challenge);
            assert!(key.open(&sized, &challenge).is_none(), "{secret_len}");
        }
    }

    #[test]
    fn malformed_blocks_never_open_a_session_with_a_known_secret() {
        let key = ServerKey::generate().unwrap();
        let challenge = random_challenge().unwrap();
        let sealed_challenge = sealed(&key, &challenge);
        let known = [[0; 16], [1; 16], [0xff; 16]];
        for block in [vec![], vec![1; 127], vec![0; 128], vec![0xff; 128]] {
            let response = EncryptionResponse {
                secret: block.clone(),
                challenge: sealed_challenge.clone(),
            };
            let opened = key.open(&response, &challenge);
            assert!(opened.is_none_or(|secret| !known.contains(&secret.0)));
            let response = EncryptionResponse {
                secret: sealed(&key, &[1; 16]),
                challenge: block,
            };
            assert!(key.open(&response, &challenge).is_none());
        }
    }

    #[test]
    fn challenges_are_not_repeated() {
        let drawn: std::collections::HashSet<_> =
            (0..64).map(|_| random_challenge().unwrap()).collect();
        assert!(drawn.len() > 60);
    }
}
