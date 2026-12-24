use verdigris_protocol::commands::{Fault, Named};
use verdigris_protocol::play::packet_ids::clientbound::SET_TIME;
use verdigris_protocol::{Arg, Component};

use super::call::{Call, Outcome};
use super::text::text;
use crate::broadcast_to_all;
use crate::time::{
    CLOCKS, Clock, OVERWORLD_CLOCK, THE_END_CLOCK, canonical_marker, move_to_marker, parse_marker,
    timeline,
};

const THE_END: &str = "minecraft:the_end";
const RESULT_LIMIT: i64 = i32::MAX as i64;

fn result(ticks: i64) -> i32 {
    (ticks % RESULT_LIMIT) as i32
}

fn count(ticks: i64) -> Arg {
    i32::try_from(ticks).map_or(Arg::Long(ticks), Arg::Int)
}

fn refusal(key: &str, args: impl IntoIterator<Item = Arg>) -> Fault {
    let line = args
        .into_iter()
        .fold(Component::translate(key), Component::with);
    Fault::saying(line)
}

struct Dial<'c> {
    call: &'c Call,
    index: usize,
}

impl Dial<'_> {
    fn name(&self) -> Arg {
        text(CLOCKS[self.index])
    }

    fn turn<T>(&self, change: impl FnOnce(&mut Clock) -> T) -> T {
        let registry = &self.call.realm.registry;
        let (done, payload) = registry.with_clock(self.index, change);
        broadcast_to_all(registry, SET_TIME, &payload);
        done
    }

    fn turn_if(&self, change: impl FnOnce(&mut Clock) -> bool) -> bool {
        let registry = &self.call.realm.registry;
        let (changed, payload) = registry.with_clock(self.index, change);
        if changed {
            broadcast_to_all(registry, SET_TIME, &payload);
        }
        changed
    }

    fn total(&self) -> i64 {
        let registry = &self.call.realm.registry;
        registry.with_clock(self.index, |clock| clock.total).0
    }

    fn set(&self, ticks: i32) -> Outcome {
        let total = i64::from(ticks);
        let moved = self.turn_if(|clock| {
            let moves = clock.total != total;
            if moves {
                clock.move_to(total);
            }
            moves
        });
        if !moved {
            let args = [self.name(), Arg::Int(ticks)];
            return Err(refusal("commands.time.set.already_at_time", args));
        }
        self.tell_total(total)
    }

    fn tell_total(&self, total: i64) -> Outcome {
        let line = Component::translate("commands.time.set.absolute")
            .with(self.name())
            .with(count(total));
        self.call.announce(&line);
        Ok(result(total))
    }

    fn add(&self, ticks: i32) -> Outcome {
        let total = self.turn(|clock| {
            clock.add(i64::from(ticks));
            clock.total
        });
        self.tell_total(total)
    }

    fn set_marker(&self, asked: &str) -> Outcome {
        let known = canonical_marker(asked).zip(parse_marker(asked));
        let Some((name, marker)) = known.filter(|_| self.index == OVERWORLD_CLOCK) else {
            let args = [text(asked), self.name()];
            return Err(refusal("commands.time.no_time_marker_found", args));
        };
        let moved = self.turn(|clock| {
            let target = move_to_marker(clock.total, marker);
            clock.move_to(target.unwrap_or(clock.total));
            target
        });
        let Some(total) = moved else {
            let args = [self.name(), text(name)];
            return Err(refusal("commands.time.set.already_at_time_marker", args));
        };
        let line = Component::translate("commands.time.set.time_marker")
            .with(self.name())
            .with(text(name));
        self.call.announce(&line);
        Ok(result(total))
    }

    fn pause(&self, paused: bool) -> Outcome {
        let changed = self.turn_if(|clock| std::mem::replace(&mut clock.paused, paused) != paused);
        let (done, already) = if paused {
            ("commands.time.pause", "commands.time.pause.already_paused")
        } else {
            (
                "commands.time.resume",
                "commands.time.pause.already_running",
            )
        };
        if !changed {
            return Err(refusal(already, [self.name()]));
        }
        self.call
            .announce(&Component::translate(done).with(self.name()));
        Ok(1)
    }

    fn rate(&self, rate: f32) -> Outcome {
        let changed = self.turn_if(|clock| std::mem::replace(&mut clock.rate, rate) != rate);
        let args = [self.name(), Arg::Float(rate)];
        if !changed {
            return Err(refusal("commands.time.rate.already_same", args));
        }
        let line = Component::translate("commands.time.rate");
        self.call
            .announce(&args.into_iter().fold(line, Component::with));
        Ok(1)
    }

    fn query(&self, key: &str, subject: Arg, ticks: i64) -> Outcome {
        let line = Component::translate(format!("commands.time.query.{key}"));
        self.call.tell(&line.with(subject).with(count(ticks)));
        Ok(result(ticks))
    }

    fn query_line(&self, repetitions: bool) -> Outcome {
        let line: &Named = self.call.need("timeline")?;
        let name = line.name.as_str();
        let known = timeline(name).filter(|_| self.index == OVERWORLD_CLOCK);
        let Some(period) = known else {
            let args = [text(name), self.name()];
            return Err(refusal("commands.time.wrong_timeline_for_clock", args));
        };
        let total = self.total();
        if repetitions {
            let passed = period.map_or(0, |period| total / period);
            return self.query("timeline.repetitions", text(name), passed);
        }
        let ticks = period.map_or(total, |period| total % period);
        self.query("timeline", text(name), ticks)
    }
}

pub(super) async fn time(call: &Call) -> Outcome {
    let named = call.given::<&Named>("clock");
    let index = match named {
        Some(clock) => CLOCKS.iter().position(|known| *known == clock.name),
        None if call.source.dimension == THE_END => Some(THE_END_CLOCK),
        None => Some(OVERWORLD_CLOCK),
    };
    let index = index.ok_or_else(|| Fault::new("command.failed"))?;
    let dial = Dial { call, index };
    let route = call.route();
    let action = route.strip_prefix("time of clock ");
    match action.or(route.strip_prefix("time ")).unwrap_or(route) {
        "set time" => dial.set(call.need("time")?),
        "set timemarker" => dial.set_marker(call.need("timemarker")?),
        "add time" => dial.add(call.need("time")?),
        "pause" => dial.pause(true),
        "resume" => dial.pause(false),
        "rate rate" => dial.rate(call.need("rate")?),
        "query time" => dial.query("absolute", dial.name(), dial.total()),
        "query timeline" => dial.query_line(false),
        "query timeline repetition" => dial.query_line(true),
        "query gametime" => {
            let now = call.realm.registry.time_snapshot().0;
            let line = Component::translate("commands.time.query.gametime").with(count(now));
            call.tell(&line);
            Ok(result(now))
        }
        _ => Err(Fault::new("command.failed")),
    }
}
