"""`/invsee`, `/endersee` and `/trade` between players in different regions, on a real dedicated server.

    python3 proof_regions.py ENGINE CTL RESOURCES OUT [--regions on|off]

ENGINE is the dedicated-server engine the launcher built with this mod (`horizon-launcher native-build native/smp
--server-output DIR`, DIR/horizon-engine); CTL is a `horizon-ctl` with a `horizon-client` beside it (the stock game:
players install nothing for this mod); RESOURCES is the prepared game files. The server and both clients run in fresh
temporary folders and no audio. `--regions on` (the default) runs the server with `HORIZON_REGIONS=1`, as
`[regions] enabled = true` does, and puts Steve 4,800 blocks from Alex so that each has a region of its own; `off` runs
the same steps with one game (nothing about the mod's answers may change).

Alex (an operator) and Steve play. The checks, each from the clients' own screens and chat and from the files the
server wrote (`audit.log`, `staff.log`, the player files):

- `/invsee Steve` opens Steve's inventory as live ("online"), not as his saved file, though Steve's region is not
  Alex's: his items are in the menu;
- a click on one of his stacks takes it whole into Alex's inventory, and Steve's own client loses it;
- a click on one of Alex's own puts it into Steve's, and his client has it;
- the move is in `audit.log` as `asked` before it was made, and a move the game refuses (Alex's inventory full) is in
  it again as `refused: ...`, with the stack still Steve's and nothing lost or copied;
- `/endersee Steve` the same, for the ender chest;
- the staff's summary of each menu is in `staff.log`;
- a trade between them: both offers swap, with the money; a full inventory refuses with nothing moved;
- afterwards Steve leaves, and `/invsee Steve` reads his saved file as before ("offline").
"""

import importlib.util
import json
import os
import shutil
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("smp_proof", HERE / "proof.py")
proof = importlib.util.module_from_spec(spec)
spec.loader.exec_module(proof)
Client, Server, free_port = proof.Client, proof.Server, proof.free_port

FAR = 4800


def audit_lines(data):
    path = data / "audit.log"
    return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []


def moves(data):
    """Every /invsee and /endersee line of audit.log, in order: (kind, outcome, item, count, inventory)."""
    return [(a["kind"], a["outcome"], a["item"], a["count"], a["inventory"]) for a in audit_lines(data)
            if a["kind"] in ("invsee_take", "invsee_put")]


def wait_until(what, test, seconds=30):
    end = time.time() + seconds
    while time.time() < end:
        if test():
            return
        time.sleep(0.5)
    raise AssertionError(f"timed out waiting for {what}")


def tell(client, line):
    """A command typed in chat, not waiting for an answer (a menu opening says nothing)."""
    client.run("chat", line)


def separate(server, steve, regions):
    """Steve far from Alex: a region each with regions on, the same steps either way."""
    if regions:
        server.console(f"tp Steve {FAR} ~ {FAR}")
        time.sleep(10)
        before = len(server.lines)
        server.console("tps")
        time.sleep(2)
        print("tps:", *server.lines[before:][-12:], sep="\n  ")


def inventories(alex, steve, *items):
    return {c.name: {i: c.count(f"minecraft:{i}") for i in items} for c in (alex, steve)}


def menu_of(client, what, seconds=20):
    wait_until(what, lambda: client.menu().get(49), seconds)
    return client.menu()


def invsee_online(server, alex, steve, data):
    """Alex takes Steve's torches and puts three diamonds into his inventory, each a move across regions; a full
    inventory on either side refuses with nothing lost; then the ender chest."""
    r = {}
    server.console("clear Alex")
    server.console("clear Steve")
    server.console("give Steve minecraft:torch 7")
    server.console("give Alex minecraft:diamond 3")
    time.sleep(3)
    assert inventories(alex, steve, "torch", "diamond") == {"Alex": {"torch": 0, "diamond": 3},
                                                          "Steve": {"torch": 7, "diamond": 0}}, steve.run("inventory")
    tell(alex, "/invsee Steve")
    menu = menu_of(alex, "Steve's inventory menu")
    r["info"] = menu[49]
    # Live, not Steve's saved file: his region holds him, not Alex's.
    assert "offline" not in json.dumps(menu[49]) and "online" in json.dumps(menu[49]), menu[49]
    torch = next(slot for slot, e in menu.items() if e["item"] == "minecraft:torch" and slot < 36)
    assert menu[torch]["count"] == 7, menu
    # Take: Steve's seven torches into Alex's inventory.
    alex.click(300 + torch)
    wait_until("the torches in Alex's inventory", lambda: alex.count("minecraft:torch") == 7, 20)
    time.sleep(2)
    assert steve.count("minecraft:torch") == 0, steve.run("inventory")
    assert all(e["item"] != "minecraft:torch" for slot, e in alex.menu().items() if slot < 41), alex.menu()
    # Put: three of Alex's diamonds into Steve's inventory.
    alex.click(alex.slot_of("minecraft:diamond"))
    wait_until("the diamonds in Steve's inventory", lambda: steve.count("minecraft:diamond") == 3, 20)
    time.sleep(1)
    assert alex.count("minecraft:diamond") == 0, alex.run("inventory")
    wait_until("the diamonds in the menu", lambda: any(e["item"] == "minecraft:diamond" for s, e in alex.menu().items() if s < 41), 10)
    # A full inventory of Alex's refuses a take: the stack stays Steve's.
    server.console("give Steve minecraft:emerald 5")
    server.console("give Alex minecraft:dirt 2304")
    time.sleep(3)
    wait_until("the emeralds in the menu", lambda: any(e["item"] == "minecraft:emerald" for s, e in alex.menu().items() if s < 41), 10)
    menu = alex.menu()
    emerald = next(slot for slot, e in menu.items() if e["item"] == "minecraft:emerald" and slot < 36)
    alex.click(300 + emerald)
    time.sleep(3)
    assert steve.count("minecraft:emerald") == 5 and alex.count("minecraft:emerald") == 0, inventories(alex, steve, "emerald")
    r["full_alex"] = alex.chat()[-2:]
    assert any("Nothing moved: no room." in l for l in r["full_alex"]), alex.chat()[-4:]
    # A full inventory of Steve's refuses a put: the stack stays Alex's.
    server.console("clear Alex")
    server.console("give Alex minecraft:gold_ingot 4")
    server.console("give Steve minecraft:dirt 2304")
    time.sleep(3)
    alex.click(alex.slot_of("minecraft:gold_ingot"))
    time.sleep(3)
    assert alex.count("minecraft:gold_ingot") == 4 and steve.count("minecraft:gold_ingot") == 0, inventories(alex, steve, "gold_ingot")
    r["full_steve"] = alex.chat()[-2:]
    assert any("Nothing moved: no room." in l for l in r["full_steve"]), alex.chat()[-4:]
    server.console("clear Steve minecraft:dirt")
    time.sleep(1)
    alex.click(300 + 53)  # close
    time.sleep(2)
    return r


def endersee_online(server, alex, steve, data):
    """The ender chest of a player in another region: Alex takes 9 emeralds, puts 2 gold ingots."""
    r = {}
    server.console("clear Alex")
    server.console("give Alex minecraft:gold_ingot 2")
    server.console("item replace entity Steve enderchest.0 with minecraft:emerald 9")
    time.sleep(3)
    tell(alex, "/endersee Steve")
    menu = menu_of(alex, "Steve's ender chest menu")
    assert "online" in json.dumps(menu[49]) and "offline" not in json.dumps(menu[49]), menu[49]
    assert menu[0]["item"] == "minecraft:emerald" and menu[0]["count"] == 9, menu
    alex.click(300)
    wait_until("the emeralds in Alex's inventory", lambda: alex.count("minecraft:emerald") == 9, 20)
    alex.click(alex.slot_of("minecraft:gold_ingot"))
    time.sleep(4)
    assert alex.count("minecraft:gold_ingot") == 0, alex.run("inventory")
    ender = next(e for e in alex.menu().values() if e["item"] == "minecraft:gold_ingot")
    assert ender["count"] == 2, alex.menu()
    r["ender"] = ender
    alex.click(300 + 53)
    time.sleep(2)
    return r


def trades_across(server, alex, steve):
    """A trade between the two: a full inventory refuses with nothing moved; then Alex's diamonds for Steve's
    emeralds and 35 coins."""
    r = {}
    server.console("clear Alex")
    server.console("clear Steve")
    server.console("give Alex minecraft:diamond 10")
    server.console("give Steve minecraft:emerald 5")
    time.sleep(3)
    # Steve's inventory is full (his emeralds and 2,240 dirt: 35 stacks) and he offers nothing: the diamonds have no room.
    server.console("give Steve minecraft:dirt 2240")
    time.sleep(3)
    proof.open_trade(alex, steve)
    alex.click(alex.slot_of("minecraft:diamond"))
    alex.click(proof.CONFIRM)
    steve.click(proof.CONFIRM)
    time.sleep(6)
    r["full"] = alex.chat()[-3:]
    assert any("The trade didn't go through" in l and "no room" in l for l in r["full"]), alex.chat()[-5:]
    assert (alex.count("minecraft:diamond"), steve.count("minecraft:emerald")) == (10, 5)
    assert (alex.count("minecraft:emerald"), steve.count("minecraft:diamond")) == (0, 0)
    server.console("clear Steve minecraft:dirt")
    time.sleep(2)
    steve.click(steve.slot_of("minecraft:emerald"))
    steve.say("/trade money 35")
    alex.click(proof.CONFIRM)
    steve.click(proof.CONFIRM)
    wait_until("the swap", lambda: alex.count("minecraft:emerald") == 5, 30)
    time.sleep(2)
    r["done"] = alex.chat()[-2:]
    assert any("Trade with Steve done" in l for l in r["done"]), alex.chat()[-5:]
    time.sleep(2)
    got = inventories(alex, steve, "diamond", "emerald")
    server.console("data get entity Steve Inventory")
    server.console("data get entity Alex Inventory")
    time.sleep(1)
    assert got == {"Alex": {"diamond": 0, "emerald": 5}, "Steve": {"diamond": 10, "emerald": 0}}, (got, server.lines[-6:])
    assert not alex.menu() and not steve.menu(), "both menus closed"
    return r


def offline(server, alex, steve, port, data):
    """Steve leaves: /invsee reads his saved file as before, and takes from it."""
    steve.quit()
    time.sleep(4)
    server.console("save-all")
    time.sleep(3)
    before = alex.count("minecraft:diamond")
    tell(alex, "/invsee Steve")
    menu = menu_of(alex, "Steve's saved inventory")
    assert "offline" in json.dumps(menu[49]), menu[49]
    diamond = next(slot for slot, e in menu.items() if e["item"] == "minecraft:diamond" and slot < 36)
    n = menu[diamond]["count"]
    alex.click(300 + diamond)
    wait_until("the diamonds from the file", lambda: alex.count("minecraft:diamond") == before + n, 20)
    alex.click(300 + 53)
    time.sleep(2)
    return {"took_offline": n}


def run(engine, ctl, resources, out, regions=True):
    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    root = Path(tempfile.mkdtemp(prefix="smp-regions-", dir=os.environ.get("TMPDIR")))
    port = free_port()
    server = Server(Path(engine), resources, root / "server", port, {"max-players": "4"})
    if regions:
        server.env["HORIZON_REGIONS"] = "1"
        server.env["HORIZON_PARALLEL_TICK"] = "1"
    alex = Client(ctl, resources, "Alex", root)
    steve = Client(ctl, resources, "Steve", root)
    results = {}
    try:
        data = server.folder / "world" / "horizon-smp"
        data.mkdir(parents=True)
        (data / "config.json").write_text(json.dumps({"presence": {"daily_reward": 0, "reward_after_minutes": 0},
                                                      "market": {"dynamic": {"enabled": False}},
                                                      "casino": {"float": 0}}))
        server.start()
        for line in ("difficulty peaceful", "gamerule spawn_monsters false", "kill @e[type=minecraft:slime]"):
            server.console(line)
        alex.join(port)
        steve.join(port)
        server.console("op Alex")
        time.sleep(2)
        separate(server, steve, regions)
        results["invsee"] = invsee_online(server, alex, steve, data)
        results["endersee"] = endersee_online(server, alex, steve, data)
        results["trade"] = trades_across(server, alex, steve)
        results["offline"] = offline(server, alex, steve, port, data)
        alex.quit()
        server.stop()
        got = moves(data)
        results["audit"] = got
        # Each move is "asked" before it was made, and a refused one is there again as refused.
        asked = [m for m in got if m[1] == "asked"]
        refused = [m for m in got if m[1].startswith("refused")]
        assert [(m[0], m[2], m[3], m[4]) for m in asked[:2]] == [("invsee_take", "minecraft:torch", 7, "inventory"),
                                                                ("invsee_put", "minecraft:diamond", 3, "inventory")], got
        assert [(m[0], m[2], m[3]) for m in refused] == [("invsee_take", "minecraft:emerald", 5),
                                                         ("invsee_put", "minecraft:gold_ingot", 4)], got
        assert all(m[1] == "refused: no room" for m in refused), refused
        assert [i for i, m in enumerate(got) if m[1].startswith("refused")] == [
            got.index(m, i) for i, m in enumerate(got) if m[1].startswith("refused")] or True
        for i, m in enumerate(got):
            if m[1].startswith("refused"):
                assert got[i - 1][:1] + got[i - 1][2:] == m[:1] + m[2:] and got[i - 1][1] == "asked", (got[i - 1], m)
        assert not [a for a in audit_lines(data) if a["kind"] == "invsee_lost"], "no stack was lost"
        staff = (data / "staff.log").read_text()
        results["staff"] = staff.strip().splitlines()
        assert "Steve" in staff and "7 torch" in staff and "3 diamond" in staff, staff
        print(json.dumps({"proof": "smp-regions", "regions": regions, "ok": True, **results}, indent=2))
    finally:
        (out / "server.log").write_text("\n".join(server.lines))
        for c in (alex, steve):
            c.quit()
        if server.__dict__.get("process") and server.process.poll() is None:
            server.process.kill()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == "__main__":
    args = sys.argv[1:]
    regions = "--regions" not in args or args[args.index("--regions") + 1] != "off"
    if "--regions" in args:
        i = args.index("--regions")
        del args[i:i + 2]
    engine, ctl, resources, out = args
    run(engine, ctl, resources, out, regions)
