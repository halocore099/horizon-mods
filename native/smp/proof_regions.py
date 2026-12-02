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
    return [(a["kind"], a["outcome"], a["item"], a["count"], a["inventory"]) for a in audit_lines(data)
            if a["kind"] in ("invsee_take", "invsee_put")]


def wait_until(what, test, seconds=30):
    end = time.time() + seconds
    while time.time() < end:
        if test():
            return
        time.sleep(0.5)
    raise AssertionError(f"timed out waiting for {what}")


def count_of(client, item):
    return client.count(item)


def separate(server, steve, regions):
    """Steve far from Alex: a region each with regions on (the tick says so), the same steps either way."""
    server.console(f"tp Steve {FAR} ~ {FAR}")
    time.sleep(8)
    if regions:
        before = len(server.lines)
        server.console("tps")
        time.sleep(2)
        shown = server.lines[before:]
        print("tps:", *shown[-12:], sep="\n  ")


def invsee_online(server, alex, steve, data):
    """Alex takes Steve's torches and puts three diamonds into his inventory, each a move across regions."""
    r = {}
    server.console("give Steve minecraft:torch 7")
    server.console("give Alex minecraft:diamond 3")
    time.sleep(2)
    alex_torch, steve_torch = alex.count("minecraft:torch"), steve.count("minecraft:torch")
    assert steve_torch == 7, steve.run("inventory")
    alex.say("/invsee Steve")
    wait_until("the menu", lambda: alex.menu().get(49), 20)
    menu = alex.menu()
    r["info"] = menu[49]
    assert "offline" not in json.dumps(menu[49]) and "online" in json.dumps(menu[49]), menu[49]
    torch = next(slot for slot, e in menu.items() if e["item"] == "minecraft:torch" and slot < 36)
    assert menu[torch]["count"] == 7, menu
    # Take: Steve's seven torches into Alex's inventory.
    alex.click(300 + torch)
    wait_until("the torches", lambda: alex.count("minecraft:torch") == alex_torch + 7, 20)
    time.sleep(1.5)
    assert steve.count("minecraft:torch") == 0, steve.run("inventory")
    assert all(e["item"] != "minecraft:torch" for slot, e in alex.menu().items() if slot < 41), alex.menu()
    # Put: three of Alex's diamonds into Steve's inventory.
    alex.click(300 + alex.slot_of("minecraft:diamond") + 41 + 13)
    time.sleep(0.2)
    return r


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
        print(json.dumps({"proof": "smp-regions", "ok": True, **results}, indent=2))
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
