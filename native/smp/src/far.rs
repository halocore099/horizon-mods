//! Work for a player another region holds (docs/hosting.md, "What changes with regions on").
//!
//! With `[regions] enabled = true` a server ticks several games at once, one per region, and a mod's hook runs in the
//! game that holds the player or chunk it is about. What a mod reads of a player another region holds (their name,
//! place, health) and what it sends them (chat, the action bar, the Tab list) works from every game; their
//! inventory, their menus and their body are their region's. [`Game::at`] runs a piece of work there: now when this
//! game holds the player, else at the start of the next tick of the game that does, through a
//! `schedule_entity_task`. With regions off one game holds everyone, and the work runs now.
//!
//! The work is a closure kept here under a token; `Hooks::scheduled_task` (lib.rs) hands the token back and the
//! closure runs with the game of the region.

use crate::host::Game;
use mod_api::ServerHost;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// This mod's `[mod] id`: the `owner` of the tasks it schedules.
pub const OWNER: &str = "smp";

/// A piece of work for the game of one region.
pub type Work = Box<dyn for<'a, 'b> FnOnce(&'a mut Game<'b>) + Send>;

/// How long a task may wait for its player before it is given up: the engine drops an entity task 100 ticks past
/// due when no game holds the entity (5 s), and this is the longer time after which a leftover closure is freed.
const GIVE_UP_MS: i64 = 30_000;

static JOBS: Mutex<Option<HashMap<u64, (i64, Work)>>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(1);

fn jobs() -> std::sync::MutexGuard<'static, Option<HashMap<u64, (i64, Work)>>> {
    let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    jobs.get_or_insert_with(HashMap::new);
    jobs
}

impl Game<'_> {
    /// Whether this game holds the online player: their connection, inventory and menus are here. True for every
    /// online player with regions off. False for a player who is not on, or whom another region holds (a read of
    /// their hotbar slot answers only where they are).
    pub fn holds(&self, uuid: u128) -> bool {
        let h: &dyn ServerHost = &*self.h;
        h.player(uuid).is_some_and(|p| p.selected_slot(h).is_some())
    }

    /// Whether another region holds the online player: what is theirs (menus, inventory, body) is done there.
    pub fn far(&self, uuid: u128) -> bool {
        self.is_online(uuid) && !self.holds(uuid)
    }

    /// Whether the player is on the server, in this game or another region's.
    pub fn is_online(&self, uuid: u128) -> bool {
        self.h.player(uuid).is_some()
    }

    /// Runs `work` in the game that holds the player `uuid` after `delay` ticks (at least one: a task never fires
    /// in the tick that scheduled it). False when the player is not on, or the scheduler refused: `work` is
    /// dropped unrun.
    pub fn later(
        &mut self,
        uuid: u128,
        delay: u32,
        work: impl for<'a, 'b> FnOnce(&'a mut Game<'b>) + Send + 'static,
    ) -> bool {
        let Some(player) = self.h.player(uuid) else {
            return false;
        };
        let token = NEXT.fetch_add(1, Relaxed);
        let now = crate::now_ms();
        {
            let mut jobs = jobs();
            let map = jobs.as_mut().expect("made");
            map.retain(|_, (made, _)| now - *made < GIVE_UP_MS);
            map.insert(token, (now, Box::new(work)));
        }
        match self
            .h
            .schedule_entity_task(player.entity(), delay.max(1), token)
        {
            Ok(Some(_)) => true,
            _ => {
                jobs().as_mut().expect("made").remove(&token);
                false
            }
        }
    }

    /// Runs `work` where the player is: now when this game holds them, else at the start of the next tick of the
    /// game that does. False (and `work` never runs) when the player is not on.
    pub fn at(
        &mut self,
        uuid: u128,
        work: impl for<'a, 'b> FnOnce(&'a mut Game<'b>) + Send + 'static,
    ) -> bool {
        if self.holds(uuid) {
            work(self);
            return true;
        }
        self.later(uuid, 1, work)
    }
}

/// A scheduled task of this mod is due, in the game that holds its player: runs its work.
pub fn due(host: &mut dyn ServerHost, token: u64) {
    let work = jobs().as_mut().expect("made").remove(&token);
    if let Some((_, work)) = work {
        work(&mut Game::new(host));
    }
}

/// The world closes: nothing waiting runs in the next world.
pub fn clear() {
    jobs().as_mut().expect("made").clear();
}
