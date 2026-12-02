// `/invsee` and `/endersee` (smp_invsee's rules): the menus open, their
// clicks and closings, the inventories through the native helpers
// (`native_inventory`, `native_move_stack`), each move in the SMP's audit
// log, the staff's summary in the server log, `staff.log` and the chat of
// the other operators on. Its own state, apart from the SMP's.
//
// With regions on, the operator's menu is in the operator's region and the
// target's inventory in the target's: a read of it runs there (`Game::at`),
// and the result comes back to the operator's menu. A move between two
// regions is a take in one and a give in the other; the stack is in neither
// inventory in between, so a refusal in the second puts it back, never a
// copy. Nothing runs while no menu is open: a menu's refresh is a task the
// operator's region schedules for itself each second.

use crate::{
    glue as smp_glue,
    host::{Game, NativeInventoryKind, NativeServerPlayer, native_menu_inventory_slot},
    smp_economy::{Out, Player},
    smp_invsee::{self, Cell, Click, Invsee, Kind, Move, MovePlan},
    smp_store, smp_switch,
    text::{self, Text, TextExt},
};
use mod_api::{Command, ItemStack};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

struct State {
    invsee: Invsee<Held>,
    /// The refresh each open menu runs once a second belongs to one opening: a menu opened again, or closed,
    /// ends the older one's chain.
    chain: HashMap<u128, u64>,
    next_chain: u64,
    /// Operators whose last move is still on its way (a take in one region, a give in another): their clicks
    /// wait for it.
    busy: HashSet<u128>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    s.get_or_insert_with(|| State {
        invsee: Invsee::default(),
        chain: HashMap::new(),
        next_chain: 0,
        busy: HashSet::new(),
    });
    s
}

/// The ticks between a menu's refreshes: one second.
const REFRESH: u32 = 20;

/// A stack with its item id and count, which the stack's own handle doesn't give without the game.
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    id: String,
    count: u32,
    stack: ItemStack,
}

impl smp_invsee::Stack for Held {
    fn id(&self) -> String {
        self.id.clone()
    }
    fn count(&self) -> u32 {
        self.count
    }
}

fn held(game: &Game<'_>, stack: ItemStack) -> Held {
    Held {
        id: game.item_id(&stack),
        count: stack.count(),
        stack,
    }
}

fn native(kind: Kind) -> NativeInventoryKind {
    match kind {
        Kind::Player => NativeInventoryKind::Main,
        Kind::Ender => NativeInventoryKind::Ender,
    }
}

/// What a read of a player's inventory gave: the slots and whether they are live, or why not.
type Read = Result<(Vec<Option<Held>>, bool), String>;

/// A read made already, where the player is, for the rules to take as theirs.
struct Preloaded(Option<Read>);

impl smp_invsee::World<Held> for Preloaded {
    fn read(&mut self, _: u128, _: Kind) -> Read {
        self.0
            .take()
            .unwrap_or_else(|| Err("nothing was read".into()))
    }
    fn move_stack(
        &mut self,
        _: (u128, Kind, usize),
        _: &Held,
        _: (u128, Kind),
    ) -> Result<(), String> {
        Err("a move is made where the player is".into())
    }
}

/// A player's inventory, from the game that holds them or their file. With regions on, a player another region
/// holds is `read_at`'s to ask for.
fn read_here(game: &mut Game<'_>, uuid: u128, kind: Kind) -> Read {
    let i = game.native_inventory(uuid, native(kind))?;
    Ok((
        i.slots
            .into_iter()
            .map(|s| s.map(|s| held(game, s)))
            .collect(),
        i.online,
    ))
}

/// Reads `target`'s inventory where they are, then runs `then` in `op`'s game with what was read: at once when
/// this game holds them or they are not on (their file), else in the region that holds them, and back.
fn read_at(
    game: &mut Game<'_>,
    op: u128,
    target: u128,
    kind: Kind,
    then: impl FnOnce(&mut Game<'_>, Read) + Send + 'static,
) {
    if game.holds(target) || !game.is_online(target) {
        let read = read_here(game, target, kind);
        return then(game, read);
    }
    let asked = game.at(target, move |there| {
        let read = read_here(there, target, kind);
        // Back to the operator's game, which may be this one by now.
        let _ = there.at(op, move |back| then(back, read));
    });
    // The player left in between: their file.
    if !asked {
        // `then` went with the closure that was dropped: the operator's next refresh asks again.
    }
}

pub fn commands(commands: &mut Vec<Command>) {
    for usage in ["invsee <player:word>", "endersee <player:word>"] {
        commands.push(Command::op(usage, smp_invsee::LEVEL));
    }
}

/// `/invsee` and `/endersee`; anything else is left to the SMP.
pub(crate) fn perform(
    game: &mut Game<'_>,
    player: &NativeServerPlayer,
    line: &str,
    ran: &mut bool,
) {
    let word = line.split(' ').next().unwrap_or_default();
    if !smp_invsee::COMMANDS.contains(&word) {
        return;
    }
    *ran = true;
    if !smp_glue::part_on(game, smp_switch::Part::Invsee) {
        let refusal = smp_glue::refusal(smp_switch::Part::Invsee);
        game.native_feedback(Text::literal(refusal).with_color(text::RED));
        return;
    }
    let me = Player {
        uuid: player.uuid,
        name: player.name.clone(),
        level: player.permission,
    };
    let find = |name: &str| smp_glue::find_player(game, name);
    let mut guard = state();
    let s = guard.as_mut().expect("made");
    let (out, open) = s.invsee.command(&me, &find, line).unwrap_or_default();
    drop(guard);
    // The menu opens at the next tick, in the operator's game (the game's inventories aren't reachable inside a
    // command).
    if let Some((target, name, kind)) = open {
        let op = me.uuid;
        game.later(op, 1, move |game| open_menu(game, op, target, name, kind));
    }
    for o in out {
        match o {
            Out::Error(e) => game.native_feedback(Text::literal(e).with_color(text::RED)),
            Out::Reply(r) => game.native_feedback(Text::literal(r)),
            _ => {}
        }
    }
}

/// The operator's game, a tick after the command: reads the target, opens the menu on it.
fn open_menu(game: &mut Game<'_>, op: u128, target: u128, name: String, kind: Kind) {
    read_at(game, op, target, kind, move |game, read| {
        let mut guard = state();
        let s = guard.as_mut().expect("made");
        match s
            .invsee
            .open(op, target, &name, kind, &mut Preloaded(Some(read)))
        {
            Ok(()) => {
                let window = game.native_open_menu(
                    op,
                    smp_invsee::ROWS,
                    title(&name, kind),
                    items(game, &s.invsee, op),
                );
                match window {
                    Some(w) => {
                        s.invsee.views.get_mut(&op).expect("opened").window = Some(w);
                        s.next_chain += 1;
                        let chain = s.next_chain;
                        s.chain.insert(op, chain);
                        drop(guard);
                        game.later(op, REFRESH, move |game| refresh(game, op, chain));
                    }
                    None => {
                        s.invsee.views.remove(&op);
                    }
                }
            }
            Err(e) => {
                drop(guard);
                game.native_tell(
                    op,
                    Text::literal(format!("Can't open {name}'s inventory: {e}."))
                        .with_color(text::RED),
                );
            }
        }
    });
}

/// Once a second while the operator's menu is open (in the operator's game, wherever they walk): the menu read
/// again. An operator gone has the menu closed and summed up.
fn refresh(game: &mut Game<'_>, op: u128, chain: u64) {
    let mut guard = state();
    let s = guard.as_mut().expect("made");
    if s.chain.get(&op) != Some(&chain) {
        return;
    }
    let Some((target, kind)) = s.invsee.views.get(&op).map(|v| (v.target, v.kind)) else {
        s.chain.remove(&op);
        return;
    };
    if !game.is_online(op) {
        s.chain.remove(&op);
        s.busy.remove(&op);
        let summary = s.invsee.close(op, &smp_store::uuid_string(op));
        drop(guard);
        if let Some(line) = summary {
            staff(game, op, &line);
        }
        return;
    }
    drop(guard);
    read_at(game, op, target, kind, move |game, read| {
        let mut guard = state();
        let s = guard.as_mut().expect("made");
        if s.chain.get(&op) != Some(&chain) {
            return;
        }
        if s.invsee.refresh(op, &mut Preloaded(Some(read))) {
            game.native_set_menu_items(op, items(game, &s.invsee, op));
        }
        drop(guard);
        game.later(op, REFRESH, move |game| refresh(game, op, chain));
    });
}

fn named(g: &Game<'_>, item: &str, name: &str, color: &str) -> ItemStack {
    g.button(item, name, color)
}

fn items(g: &Game<'_>, invsee: &Invsee<Held>, op: u128) -> Vec<Option<ItemStack>> {
    invsee
        .layout(op)
        .into_iter()
        .map(|c| match c {
            Cell::Empty => None,
            Cell::Stack(s) => Some(s.stack),
            Cell::Filler => Some(named(g, "minecraft:gray_stained_glass_pane", " ", "gray")),
            Cell::Label(l) => Some(named(
                g,
                "minecraft:light_gray_stained_glass_pane",
                l,
                "gray",
            )),
            Cell::Close => Some(named(g, "minecraft:barrier", "Close", "red")),
            Cell::Info { name, online, busy } => {
                let line = match &busy {
                    Some(b) => format!("{name}: {b} (nothing moves now)"),
                    None if online => {
                        format!("{name} (online): click theirs to take, yours to give")
                    }
                    None => format!(
                        "{name} (offline, their saved file): click theirs to take, yours to give"
                    ),
                };
                Some(named(
                    g,
                    "minecraft:player_head",
                    &line,
                    if busy.is_some() { "red" } else { "yellow" },
                ))
            }
        })
        .collect()
}

fn title(name: &str, kind: Kind) -> Text {
    Text::literal(match kind {
        Kind::Player => format!("{name}'s inventory"),
        Kind::Ender => format!("{name}'s ender chest"),
    })
}

/// The audit line of a move: written before it is made ("asked"), and
/// again when the game refused it.
fn audit(dir: &std::path::Path, m: &Move, outcome: &str) -> Result<(), String> {
    smp_glue::audit(
        dir,
        serde_json::json!({
            "kind": if m.take { "invsee_take" } else { "invsee_put" },
            "op": smp_store::uuid_string(m.op),
            "target": smp_store::uuid_string(m.target),
            "inventory": match m.kind { Kind::Player => "inventory", Kind::Ender => "ender_chest" },
            "item": m.item,
            "count": m.count,
            "outcome": outcome,
        }),
    )
}

/// The staff's line: the server log, `staff.log`, the other operators on.
fn staff(game: &mut Game<'_>, op: u128, line: &str) {
    log::warn!("[smp] staff: {line}");
    if let Some(dir) = game.native_world_dir() {
        use std::io::Write;
        let path = dir.join(smp_store::DIR).join("staff.log");
        let stamp = crate::util::stamp();
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let _ = writeln!(f, "{stamp} {line}");
        }
    }
    for p in game.native_server_players() {
        if p.uuid != op && p.permission >= smp_invsee::LEVEL {
            game.native_tell(
                p.uuid,
                Text::literal(format!("[Staff] {line}")).with_color(text::GRAY),
            );
        }
    }
}

/// What a move needs to be finished: what the audit log was told and where its files are.
#[derive(Clone)]
struct Ctx {
    m: Move,
    dir: std::path::PathBuf,
}

/// Where a player's inventory is, for a move.
#[derive(Clone, Copy)]
enum Where {
    /// This game holds them, or they are not on and their file is read.
    Here,
    /// Another region holds them.
    Far,
}

fn where_is(game: &Game<'_>, uuid: u128) -> Where {
    if game.holds(uuid) || !game.is_online(uuid) {
        Where::Here
    } else {
        Where::Far
    }
}

/// Makes the move `plan` asks for, from the operator's game, and finishes it in the operator's game. Both
/// inventories here: one atomic move. One in another region: a take where the stack is, a give where it goes, and
/// a give back when the second is refused: the stack is in no inventory in between, so never in two.
fn execute(game: &mut Game<'_>, op: u128, plan: MovePlan<Held>, ctx: Ctx) {
    let MovePlan {
        from, to, expected, ..
    } = plan;
    let stack = expected.stack;
    match (where_is(game, from.0), where_is(game, to.0)) {
        (Where::Here, Where::Here) => {
            let r = game.native_move_stack(
                (from.0, native(from.1), from.2),
                &stack,
                (to.0, native(to.1)),
            );
            finish(game, op, &ctx, r);
        }
        (Where::Far, _) => take_from_far(game, op, (from.0, native(from.1), from.2), stack, ctx),
        (_, Where::Far) => put_into_far(game, op, from.2, (to.0, native(to.1)), stack, ctx),
    }
}

/// From a player another region holds into the operator's inventory.
fn take_from_far(
    game: &mut Game<'_>,
    op: u128,
    from: (u128, NativeInventoryKind, usize),
    stack: ItemStack,
    ctx: Ctx,
) {
    let (target, kind, slot) = from;
    let again = ctx.clone();
    let asked = game.at(target, move |there| {
        if let Err(e) = there.native_take_stack(target, kind, slot, &stack) {
            return reply(there, op, ctx, Err(e));
        }
        // The stack is in hand: the operator's game gives it to them, or it goes back.
        let (kept, ctx_back) = (stack.clone(), ctx.clone());
        let sent = there.at(op, move |here| {
            match here.native_give_whole(op, NativeInventoryKind::Main, &stack) {
                Ok(()) => finish(here, op, &ctx, Ok(())),
                Err(e) => give_back(here, op, (target, kind), stack, &ctx, e),
            }
        });
        if !sent {
            // The operator left with it in hand.
            if let Err(e) = there.native_give_whole(target, kind, &kept) {
                lost(there, &ctx_back, &kept, &e);
            }
            settle_audit(&ctx_back, &Err("the operator left".into()));
        }
    });
    if !asked {
        finish(game, op, &again, Err("the player left".into()));
    }
}

/// The stack could not go where it was going: back to `to`'s inventory, and the move is finished as refused.
fn give_back(
    here: &mut Game<'_>,
    op: u128,
    to: (u128, NativeInventoryKind),
    stack: ItemStack,
    ctx: &Ctx,
    why: String,
) {
    let (target, kind) = to;
    let (kept, ctx_lost) = (stack.clone(), ctx.clone());
    let returned = here.at(target, move |there| {
        if let Err(e) = there.native_give_whole(target, kind, &stack) {
            lost(there, &ctx_lost, &stack, &e);
        }
    });
    if !returned {
        lost(here, ctx, &kept, "they left");
    }
    finish(here, op, ctx, Err(why));
}

/// From the operator's inventory into a player another region holds.
fn put_into_far(
    game: &mut Game<'_>,
    op: u128,
    slot: usize,
    to: (u128, NativeInventoryKind),
    stack: ItemStack,
    ctx: Ctx,
) {
    if let Err(e) = game.native_take_stack(op, NativeInventoryKind::Main, slot, &stack) {
        return finish(game, op, &ctx, Err(e));
    }
    let (target, kind) = to;
    let (kept, again) = (stack.clone(), ctx.clone());
    let asked = game.at(target, move |there| {
        match there.native_give_whole(target, kind, &stack) {
            Ok(()) => reply(there, op, ctx, Ok(())),
            Err(e) => {
                // Refused: back into the operator's inventory, the slot it left being free.
                let ctx_lost = ctx.clone();
                let back = stack.clone();
                if !there.at(op, move |here| {
                    give_back(here, op, (op, NativeInventoryKind::Main), back, &ctx, e)
                }) {
                    lost(there, &ctx_lost, &stack, "the operator left");
                    settle_audit(&ctx_lost, &Err("the operator left".into()));
                }
            }
        }
    });
    if !asked {
        // They left in between: back at once.
        give_back(
            game,
            op,
            (op, NativeInventoryKind::Main),
            kept,
            &again,
            "the player left".into(),
        );
    }
}

/// Hands the result of a half of a move that ran elsewhere to the operator's game, where it is finished.
fn reply(there: &mut Game<'_>, op: u128, ctx: Ctx, result: Result<(), String>) {
    let (c, r) = (ctx.clone(), result.clone());
    if !there.at(op, move |here| finish(here, op, &ctx, result)) {
        settle_audit(&c, &r);
    }
}

/// The audit line of a move the game refused (the "asked" line is already there).
fn settle_audit(ctx: &Ctx, result: &Result<(), String>) {
    if let Err(e) = result
        && let Err(err) = audit(&ctx.dir, &ctx.m, &format!("refused: {e}"))
    {
        log::error!("[smp] invsee audit: {err}");
    }
}

/// A stack that could not go back where it came from: in no inventory, so written down for the staff.
fn lost(game: &mut Game<'_>, ctx: &Ctx, stack: &ItemStack, why: &str) {
    let item = game.item_id(stack);
    log::error!(
        "[smp] invsee: {} x{} of {}'s {} is in no inventory: {why}",
        item,
        stack.count(),
        smp_store::uuid_string(ctx.m.target),
        match ctx.m.kind {
            Kind::Player => "inventory",
            Kind::Ender => "ender chest",
        }
    );
    let _ = smp_glue::audit(
        &ctx.dir,
        serde_json::json!({
            "kind": "invsee_lost",
            "op": smp_store::uuid_string(ctx.m.op),
            "target": smp_store::uuid_string(ctx.m.target),
            "item": item,
            "count": stack.count(),
            "why": why,
        }),
    );
}

/// A move is over, in the operator's game: refused ones are in the audit log as such, the menu shows what both
/// inventories hold now, and the operator is told why nothing moved.
fn finish(game: &mut Game<'_>, op: u128, ctx: &Ctx, result: Result<(), String>) {
    settle_audit(ctx, &result);
    let mut guard = state();
    let s = guard.as_mut().expect("made");
    s.busy.remove(&op);
    let open = s.invsee.views.contains_key(&op);
    let summary = if result.is_ok() && !open {
        // The menu closed while the move was on its way: its own line.
        Some(format!(
            "{} {} {} x{} {} {}'s {}",
            smp_store::uuid_string(op),
            if ctx.m.take { "took" } else { "put" },
            ctx.m.item.strip_prefix("minecraft:").unwrap_or(&ctx.m.item),
            ctx.m.count,
            if ctx.m.take { "from" } else { "into" },
            smp_store::uuid_string(ctx.m.target),
            match ctx.m.kind {
                Kind::Player => "inventory",
                Kind::Ender => "ender chest",
            }
        ))
    } else {
        None
    };
    if result.is_ok() {
        s.invsee.moved(op, &ctx.m);
    }
    let chain = s.chain.get(&op).copied();
    drop(guard);
    if let Err(e) = &result {
        game.native_tell(
            op,
            Text::literal(format!("Nothing moved: {e}.")).with_color(text::RED),
        );
    }
    if let Some(line) = summary {
        staff(game, op, &line);
    }
    if let (true, Some(chain)) = (open, chain) {
        let (target, kind) = (ctx.m.target, ctx.m.kind);
        read_at(game, op, target, kind, move |game, read| {
            let mut guard = state();
            let s = guard.as_mut().expect("made");
            if s.chain.get(&op) != Some(&chain) {
                return;
            }
            s.invsee.refresh(op, &mut Preloaded(Some(read)));
            game.native_set_menu_items(op, items(game, &s.invsee, op));
        });
    }
}

/// A click in an `/invsee` menu: true when it was one.
pub(crate) fn menu_clicked(
    game: &mut Game<'_>,
    uuid: u128,
    window: i32,
    slot: i32,
    mode: i32,
) -> bool {
    let mut guard = state();
    let s = guard.as_mut().expect("made");
    if s.invsee
        .views
        .get(&uuid)
        .is_none_or(|v| v.window != Some(window))
    {
        return false;
    }
    let Some(dir) = game.native_world_dir() else {
        return true;
    };
    if !matches!(mode, 0 | 1) {
        return true;
    }
    // Turned off since it opened: closed, nothing moves.
    if !smp_glue::part_on(game, smp_switch::Part::Invsee) {
        drop(guard);
        game.native_close_menu(uuid);
        return true;
    }
    // The last move is still on its way (it crosses regions): nothing else moves until it lands.
    if s.busy.contains(&uuid) {
        return true;
    }
    let click = match native_menu_inventory_slot(smp_invsee::SIZE, slot) {
        Some(i) => match game
            .native_player_stacks(uuid)
            .and_then(|st| st.get(i).cloned().flatten())
        {
            Some(stack) => {
                let stack = held(game, stack);
                s.invsee
                    .plan_own(uuid, i, &stack)
                    .map_or(Click::Nothing, Click::Move)
            }
            None => Click::Nothing,
        },
        None => match usize::try_from(slot).ok().filter(|&m| m < smp_invsee::SIZE) {
            Some(m) => s.invsee.plan_menu(uuid, m),
            None => Click::Nothing,
        },
    };
    match click {
        Click::Nothing => {}
        Click::Close => {
            let name = game.player_info(uuid).map(|p| p.name);
            let summary = s.invsee.close(uuid, name.as_deref().unwrap_or("?"));
            s.chain.remove(&uuid);
            drop(guard);
            game.native_close_menu(uuid);
            if let Some(line) = summary {
                staff(game, uuid, &line);
            }
        }
        Click::Move(plan) => {
            // Each move is in the audit log before it is made; one the log refuses isn't made.
            if let Err(e) = audit(&dir, &plan.m, "asked") {
                drop(guard);
                game.native_tell(
                    uuid,
                    Text::literal(format!("Nothing moved: {e}.")).with_color(text::RED),
                );
                return true;
            }
            s.busy.insert(uuid);
            drop(guard);
            let ctx = Ctx {
                m: plan.m.clone(),
                dir,
            };
            execute(game, uuid, plan, ctx);
        }
    }
    true
}

/// An `/invsee` menu closed: true when it was one.
pub(crate) fn menu_closed(game: &mut Game<'_>, uuid: u128, window: i32) -> bool {
    let mut guard = state();
    let s = guard.as_mut().expect("made");
    if s.invsee
        .views
        .get(&uuid)
        .is_none_or(|v| v.window != Some(window))
    {
        return false;
    }
    let name = game.player_info(uuid).map(|p| p.name);
    let summary = s.invsee.close(uuid, name.as_deref().unwrap_or("?"));
    s.chain.remove(&uuid);
    drop(guard);
    if let Some(line) = summary {
        staff(game, uuid, &line);
    }
    true
}
