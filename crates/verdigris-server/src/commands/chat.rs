use std::sync::Arc;

use verdigris_protocol::commands::{Fault, Message};
use verdigris_protocol::{
    Bound, CHAT_TYPE_EMOTE_HOLDER, CHAT_TYPE_MSG_INCOMING_HOLDER, CHAT_TYPE_MSG_OUTGOING_HOLDER,
    CHAT_TYPE_SAY_HOLDER, Component, DISGUISED_CHAT, Speech, disguised_chat_payload,
};

use super::call::{Call, Outcome};
use super::text::boxed;
use crate::frame_arc;
use crate::registry::{Outbound, OutboundSender};

struct Words {
    typed: String,
    shown: Component,
    decorated: bool,
}

impl Call {
    async fn words(&self, name: &str) -> Result<Words, Fault> {
        let message: &Message = self.need(name)?;
        let shown = self.message(name).await;
        Ok(Words {
            typed: message.text.clone(),
            shown: shown.unwrap_or_else(|| Component::text("")),
            decorated: !message.selectors.is_empty(),
        })
    }

    fn utterance(&self, words: &Words, bound: &Bound) -> Option<Outbound> {
        let (Some(seal), Some(sender)) = (self.source.seal, self.source.author()) else {
            let payload = disguised_chat_payload(&words.shown, bound);
            return frame_arc(DISGUISED_CHAT, &payload).map(Outbound::Frame);
        };
        let speech = Speech {
            sender,
            typed: &words.typed,
            shown: words.decorated.then_some(&words.shown),
            timestamp: seal.timestamp,
            salt: seal.salt,
        };
        let mut tail = Vec::new();
        speech.write(bound, &mut tail);
        Some(Outbound::PlayerChat(Arc::from(tail)))
    }

    fn whisper_line(&self, words: &Words, target: &Component) -> Component {
        Component::translate("commands.message.display.outgoing")
            .with(boxed(target.clone()))
            .with(boxed(words.shown.clone()))
    }

    async fn proclaim(&self, chat_type: i32, argument: &str) -> Outcome {
        let words = self.words(argument).await?;
        let bound = Bound {
            chat_type,
            name: &self.source.name,
            target: None,
        };
        let registry = &self.realm.registry;
        if let Some(said) = self.utterance(&words, &bound) {
            for sheet in registry.sheets() {
                let _ = sheet.sender.send(said.clone());
            }
        }
        Ok(1)
    }
}

pub(super) async fn say(call: &Call) -> Outcome {
    call.proclaim(CHAT_TYPE_SAY_HOLDER, "message").await
}

pub(super) async fn me(call: &Call) -> Outcome {
    call.proclaim(CHAT_TYPE_EMOTE_HOLDER, "action").await
}

fn deliver(sender: &OutboundSender, said: Option<Outbound>) {
    if let Some(said) = said {
        let _ = sender.send(said);
    }
}

pub(super) async fn msg(call: &Call) -> Outcome {
    let targets = call.players("targets").await?;
    let words = call.words("message").await?;
    let incoming = Bound {
        chat_type: CHAT_TYPE_MSG_INCOMING_HOLDER,
        name: &call.source.name,
        target: None,
    };
    for being in &targets {
        let outgoing = Bound {
            chat_type: CHAT_TYPE_MSG_OUTGOING_HOLDER,
            target: Some(&being.title),
            ..incoming
        };
        match call.source.speaker() {
            Some(speaker) => deliver(speaker, call.utterance(&words, &outgoing)),
            None => call.tell(&call.whisper_line(&words, &being.title)),
        }
        if let Some(sheet) = being.player() {
            deliver(&sheet.sender, call.utterance(&words, &incoming));
        }
    }
    Ok(targets.len() as i32)
}
