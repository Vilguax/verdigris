use serde_json::json;

use super::creature::Creature;
use super::navigator::Navigator;
use super::random::Random;
use super::species::COW;
use super::stage::Stage;
use super::steering::Steering;

const START: [f64; 3] = [0.5, 64.0, 0.5];
const NOW: i64 = 100_000;

struct Trial {
    cow: Creature,
    terrain: Stage,
    navigator: Navigator,
}

impl Trial {
    fn toward(goal: [i32; 3]) -> Self {
        let mut cow = Creature::new(&COW, START, 0.0, Random::seeded(0));
        cow.on_ground = true;
        let mut trial = Trial {
            cow,
            terrain: Stage::new("stone", &json!({})),
            navigator: Navigator::default(),
        };
        trial.head_for(goal);
        trial
    }

    fn head_for(&mut self, goal: [i32; 3]) {
        let route = self.navigator.plot(&self.cow, &self.terrain, goal, 1);
        self.navigator.set_out(&self.cow, &self.terrain, route, 1.0);
    }

    fn tick(&mut self, now: i64) {
        self.navigator
            .tick(&self.cow, &self.terrain, now, &mut Steering::default());
    }

    fn disturb(&mut self, now: i64, at: [i32; 3]) {
        self.navigator.disturb(&self.cow, &self.terrain, now, at);
    }

    fn next(&self) -> Option<usize> {
        self.navigator.route().map(|route| route.next)
    }

    fn advance(&mut self, steps: i64) {
        for tick in 1..=steps {
            let route = self.navigator.route().unwrap();
            let [x, y, z] = route.steps[route.next].at.map(f64::from);
            self.cow.pos = [x + 0.5, y, z + 0.5];
            self.tick(NOW + tick);
        }
        self.cow.pos = START;
    }
}

fn abandoned(pace: f32, stride: f64) -> Option<i64> {
    let mut trial = Trial::toward([12, 64, 0]);
    trial.cow.pace = pace;
    (1..=420).find(|&tick| {
        trial.cow.pos[0] += stride;
        trial.tick(NOW + tick);
        trial.next().is_none()
    })
}

#[test]
fn une_vache_bloquee_abandonne_au_meme_tick_que_dans_le_jeu() {
    assert_eq!(abandoned(0.2, 0.0), Some(101));
    assert_eq!(abandoned(0.25, 0.0), Some(101));
    assert_eq!(abandoned(1.0, 0.0), Some(62));
    assert_eq!(abandoned(1.0, 0.03), Some(90));
    assert_eq!(abandoned(0.2, 0.03), None);
    assert_eq!(abandoned(0.0, 0.0), None);
}

#[test]
fn seul_un_bloc_proche_du_reste_du_chemin_compte() {
    let mut touched = 0;
    let trial = Trial::toward([9, 64, 4]);
    assert_eq!(trial.navigator.route().unwrap().steps.len(), 9);
    for x in -22..=22 {
        for y in 50..=80 {
            for z in -22..=22 {
                let mut navigator = trial.navigator.clone();
                navigator.disturb(&trial.cow, &trial.terrain, 5, [x, y, z]);
                touched += usize::from(navigator.awaits());
            }
        }
    }
    assert_eq!(touched, 3078);
}

#[test]
fn un_nouveau_trace_attend_vingt_et_un_ticks_et_le_sol() {
    let near = [4, 64, 2];
    let mut trial = Trial::toward([8, 64, 3]);
    trial.disturb(NOW, near);
    assert!(!trial.navigator.awaits());
    trial.advance(2);
    let reached = Some(2);
    assert_eq!(trial.next(), reached);
    trial.disturb(NOW + 20, near);
    assert!(trial.navigator.awaits());
    assert_eq!(trial.next(), reached);
    trial.cow.on_ground = false;
    trial.tick(NOW + 21);
    assert!(trial.navigator.awaits());
    assert_eq!(trial.next(), reached);
    trial.cow.on_ground = true;
    trial.tick(NOW + 22);
    assert!(!trial.navigator.awaits());
    assert_eq!(trial.next(), Some(1));
}

#[test]
fn un_trace_en_attente_ranime_un_chemin_abandonne() {
    let mut trial = Trial::toward([8, 64, 3]);
    trial.disturb(5, [4, 64, 2]);
    trial.navigator.halt();
    assert_eq!(trial.next(), None);
    trial.tick(NOW);
    assert_eq!(trial.next(), Some(1));
}
