use verdigris_protocol::commands::{
    Coordinates, Fault, Holder, ItemInput, Message, Named, Selector, Stage, Turn, Value,
};
use verdigris_protocol::nbtfile::Tag;
use verdigris_protocol::{Arg, Component, GameMode};

use super::crowd::Being;
use super::realm::Realm;
use super::select::{Wanted, found};
use super::source::Source;
use crate::rules::Rule;

pub(crate) type Outcome = Result<i32, Fault>;

pub(crate) struct Call {
    pub(crate) realm: Realm,
    pub(crate) source: Source,
    route: String,
    arguments: Vec<(String, Value)>,
}

pub(crate) trait Taken<'v>: Sized {
    fn taken(value: &'v Value) -> Option<Self>;
}

macro_rules! taken {
    ($($taken:ty: $($shape:pat => $given:expr),+;)+) => {
        $(impl<'v> Taken<'v> for $taken {
            fn taken(value: &'v Value) -> Option<Self> {
                match value {
                    $($shape => Some($given),)+
                    _ => None,
                }
            }
        })+
    };
}

taken! {
    bool: Value::Flag(given) => *given, Value::Eyes(given) => *given;
    i32: Value::Integer(given) => *given, Value::Ticks(given) => *given;
    f32: Value::Float(given) => *given;
    f64: Value::Double(given) => *given;
    GameMode: Value::Mode(given) => *given;
    &'v str: Value::Text(given) => given;
    &'v Selector: Value::Targets(given) => given;
    &'v Holder: Value::Holder(given) => given;
    &'v Coordinates: Value::Position(given) => given;
    &'v Turn: Value::Rotation(given) => given;
    &'v ItemInput: Value::Item(given) => given;
    &'v Named: Value::Resource(given) => given;
    &'v Message: Value::Message(given) => given;
    &'v Tag: Value::Nbt(given) => given, Value::Component(given) => given;
}

impl Call {
    pub(super) fn new(realm: Realm, source: Source, route: String, stage: Stage) -> Self {
        Call {
            realm,
            source,
            route,
            arguments: stage.arguments,
        }
    }

    pub(crate) fn route(&self) -> &str {
        &self.route
    }

    pub(crate) fn given<'v, T: Taken<'v>>(&'v self, name: &str) -> Option<T> {
        let mut arguments = self.arguments.iter();
        let (_, value) = arguments.find(|(known, _)| known == name)?;
        T::taken(value)
    }

    pub(crate) fn need<'v, T: Taken<'v>>(&'v self, name: &str) -> Result<T, Fault> {
        self.given(name).ok_or_else(|| Fault::new("command.failed"))
    }

    pub(crate) async fn entities(&self, name: &str) -> Result<Vec<Being>, Fault> {
        found(
            &self.realm,
            &self.source,
            self.need(name)?,
            Wanted::Entities,
        )
        .await
    }

    pub(crate) async fn players(&self, name: &str) -> Result<Vec<Being>, Fault> {
        found(&self.realm, &self.source, self.need(name)?, Wanted::Players).await
    }

    pub(crate) async fn entity(&self, name: &str) -> Result<Being, Fault> {
        only(self.entities(name).await?, "argument.entity.toomany")
    }

    pub(crate) async fn player(&self, name: &str) -> Result<Being, Fault> {
        only(self.players(name).await?, "argument.player.toomany")
    }

    pub(crate) async fn myself(&self, wanted: Wanted) -> Result<Being, Fault> {
        let missing = match wanted {
            Wanted::Entities => "permissions.requires.entity",
            Wanted::Players => "permissions.requires.player",
        };
        let uuid = self.source.entity.ok_or_else(|| Fault::new(missing))?;
        let selector = Selector::Id(uuid);
        let found = found(&self.realm, &self.source, &selector, wanted).await;
        only(found.map_err(|_| Fault::new(missing))?, missing)
    }

    pub(crate) fn tell(&self, line: &Component) {
        let rules = &self.realm.registry.rules;
        if self.source.author().is_none() || rules.allows(Rule::SendCommandFeedback) {
            self.source.hear(line);
        }
    }

    pub(crate) fn announce(&self, line: &Component) {
        self.tell(line);
        self.source.announce(&self.realm.registry, line);
    }

    pub(crate) fn announce_count(&self, key: &str, reached: &[Being], before: &[Arg]) {
        let whom = |count: &str| Component::translate(format!("{key}.{count}"));
        let line = match reached {
            [only] => (whom("single"), only.shown()),
            many => (whom("multiple"), Arg::Int(many.len() as i32)),
        };
        let filled = before.iter().cloned().fold(line.0, Component::with);
        self.announce(&filled.with(line.1));
    }
}

fn only(found: Vec<Being>, many: &str) -> Result<Being, Fault> {
    let mut found = found.into_iter();
    match (found.next(), found.next()) {
        (Some(being), None) => Ok(being),
        _ => Err(Fault::new(many)),
    }
}
