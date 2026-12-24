use std::sync::Arc;

use tokio::sync::mpsc::UnboundedSender;
use tracing::info;
use verdigris_protocol::commands::{Bearings, Fault, failure_line};
use verdigris_protocol::{Arg, Component};

use crate::english::plain_text;
use crate::registry::{Outbound, OutboundSender, PlayerRegistry};
use crate::rules::Rule;
use crate::system_chat_frame;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Seal {
    pub(crate) timestamp: i64,
    pub(crate) salt: i64,
}

#[derive(Debug, Clone)]
pub(crate) enum Voice {
    Player { uuid: u128, sender: OutboundSender },
    Remote(UnboundedSender<Component>),
}

#[derive(Debug, Clone)]
pub(crate) struct Source {
    pub(crate) name: Component,
    pub(crate) entity: Option<u128>,
    pub(crate) pos: [f64; 3],
    pub(crate) yaw: f32,
    pub(crate) pitch: f32,
    pub(crate) eyes: f64,
    pub(crate) dimension: &'static str,
    pub(crate) level: u8,
    pub(crate) silent: bool,
    pub(crate) announces: bool,
    pub(crate) seal: Option<Seal>,
    pub(crate) voice: Voice,
}

impl Source {
    pub(crate) fn author(&self) -> Option<u128> {
        match &self.voice {
            Voice::Player { uuid, .. } => Some(*uuid),
            Voice::Remote(_) => None,
        }
    }

    pub(crate) fn speaker(&self) -> Option<&OutboundSender> {
        match &self.voice {
            Voice::Player { sender, .. } => Some(sender),
            Voice::Remote(_) => None,
        }
    }

    pub(crate) fn bearings(&self) -> Bearings {
        Bearings {
            origin: self.pos,
            eyes: self.eyes,
            yaw: self.yaw,
            pitch: self.pitch,
        }
    }

    pub(crate) fn hear(&self, line: &Component) {
        if self.silent {
            return;
        }
        match &self.voice {
            Voice::Player { sender, .. } => {
                if let Some(frame) = system_chat_frame(line) {
                    let _ = sender.send(Outbound::Frame(frame));
                }
            }
            Voice::Remote(voice) => {
                let _ = voice.send(line.clone());
            }
        }
    }

    pub(crate) fn refuse(&self, fault: &Fault, input: &str) {
        for line in fault.lines(input) {
            self.hear(&failure_line(line));
        }
    }

    pub(crate) fn announce(&self, registry: &PlayerRegistry, line: &Component) {
        if self.silent {
            return;
        }
        let mut news = Component::translate("chat.type.admin")
            .with(Arg::Comp(Box::new(self.name.clone())))
            .with(Arg::Comp(Box::new(line.clone())))
            .color("gray");
        news.style.italic = Some(true);
        if registry.rules.allows(Rule::LogAdminCommands) {
            info!(retour = ?plain_text(&news), "commande réussie");
        }
        if !self.announces || !registry.rules.allows(Rule::SendCommandFeedback) {
            return;
        }
        let Some(frame) = system_chat_frame(&news) else {
            return;
        };
        for sheet in registry.sheets() {
            if Some(sheet.uuid) != self.author() && registry.is_op(sheet.uuid, &sheet.name) {
                let _ = sheet.sender.send(Outbound::Frame(Arc::clone(&frame)));
            }
        }
    }
}
