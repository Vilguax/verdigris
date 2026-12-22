use tokio::time::{Duration, Interval, MissedTickBehavior, interval};

pub const TICK_PERIOD: Duration = Duration::from_millis(50);
const MAX_BACKLOG: Duration = Duration::from_secs(2);

pub struct TickClock {
    interval: Interval,
}

impl TickClock {
    pub fn start() -> Self {
        let mut interval = interval(TICK_PERIOD);
        interval.set_missed_tick_behavior(MissedTickBehavior::Burst);
        TickClock { interval }
    }

    pub async fn tick(&mut self) {
        let due = self.interval.tick().await;
        if due.elapsed() > MAX_BACKLOG {
            self.interval.reset();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::{Instant, advance};

    #[tokio::test(start_paused = true)]
    async fn late_ticks_are_caught_up_at_once() {
        let mut clock = TickClock::start();
        clock.tick().await;
        let origin = Instant::now();
        advance(TICK_PERIOD * 10).await;
        for _ in 0..10 {
            clock.tick().await;
        }
        assert!(origin.elapsed() < TICK_PERIOD * 11, "dix ticks en retard");
        clock.tick().await;
        assert!(origin.elapsed() >= TICK_PERIOD * 11, "cadence reprise");
    }

    #[tokio::test(start_paused = true)]
    async fn a_long_freeze_is_not_replayed() {
        let mut clock = TickClock::start();
        clock.tick().await;
        advance(Duration::from_secs(3600)).await;
        let origin = Instant::now();
        clock.tick().await;
        assert!(origin.elapsed() < TICK_PERIOD);
        for _ in 0..3 {
            clock.tick().await;
        }
        assert!(origin.elapsed() >= TICK_PERIOD * 3, "une heure non rejouée");
    }
}
