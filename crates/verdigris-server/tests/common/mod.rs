use verdigris_protocol::{write_string, write_var_int};

pub const NEAR: i8 = 2;

pub fn client_information(view_distance: i8, skin: u8, main_hand: i32) -> Vec<u8> {
    let mut body = Vec::new();
    write_string("en_us", &mut body);
    body.extend_from_slice(&view_distance.to_be_bytes());
    write_var_int(0, &mut body);
    body.push(1);
    body.push(skin);
    write_var_int(main_hand, &mut body);
    body.extend_from_slice(&[0, 1]);
    write_var_int(0, &mut body);
    body
}
