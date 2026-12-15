"""Windows hidden GPUI benchmark. Pass a Release mynote unit-test executable."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import tempfile
import time
import uuid


def sample(exe, n, runs, temp):
    root = temp / str(n)
    root.mkdir()
    for i in range(n):
        (root / f"{i}.md").write_text(
            f"---\nid: demo-{i}\ntitle: Note {i}\ncreated: '2026-10-01T00:00:00Z'\n"
            "updated: '2026-10-01T10:00:00Z'\n---\n\n- [ ] 今天的工作\n" +
            "Markdown 中文段落 ".join(["Hello"] * 30), encoding="utf-8")
    # Work with a fresh disposable workspace, never the user's vault.
    key = hashlib.sha256(("\\\\?\\" + str(root)).encode()).hexdigest()
    vaults = Path(os.environ["APPDATA"]) / "mynote" / "vaults"
    vaults.mkdir(parents=True, exist_ok=True)
    marker = vaults / (key + ".id")
    uid = uuid.uuid4().hex
    dbdir = vaults / ("plain-" + uid)
    with marker.open("x") as f:
        f.write(uid)
    dbdir.mkdir()
    try:
        (dbdir / "workspace.json").write_text(json.dumps({"tabs": [
            dict(id="demo-0", pinned=False, temporary=False, back=[], forward=[])]}))
        db = dbdir / "index.sqlite"
        env = dict(os.environ, MYNOTE_SMOKE_CATALOG=str(root),
                   MYNOTE_SMOKE_ACTIVE="demo-0", MYNOTE_PROBE_SIZE=str(n))
        for warm in [False, True]:
            results = []
            for _ in range(runs):
                if not warm:
                    for ext in ("", "-wal", "-shm"):
                        Path(str(db) + ext).unlink(missing_ok=True)
                else:
                    with sqlite3.connect(db) as conn:
                        count = conn.execute("select count(*) from catalog").fetchone()[0]
                        if count != n:
                            for i in range(n):
                                data = dict(id=f"demo-{i}", title=f"Note {i}", folder="", snippet="",
                                            pinned=False, encrypted=False, source="user", tags=[],
                                            created=1790812800000, updated=1790848800000, wordCount=450,
                                            filePath=str(root / f"{i}.md"), relPath=f"{i}.md")
                                conn.execute("insert or replace into catalog values (?,?)",
                                             (data['id'], json.dumps(data).encode()))
                    conn.close()
                t = time.perf_counter()
                proc = subprocess.run([exe, "--exact", "ui::smoke::native_workspace_smoke",
                                       "--ignored", "--nocapture"], env=env, capture_output=True,
                                      creationflags=subprocess.CREATE_NO_WINDOW, timeout=90)
                if proc.returncode:
                    raise RuntimeError(proc.stdout[-800:], proc.stderr[-6000:])
                row = re.search(rb"probe_us=([0-9,]+)", proc.stdout)
                if not row or not db.exists():
                    raise RuntimeError("Missing measurements or unexpected workspace location", proc.stdout)
                results.append([round(int(x)/1000, 2) for x in row[1].split(b",")] +
                               [round((time.perf_counter() - t)*1000, 2)])
            print(n, "warm" if warm else "cold", "frame/list/active/index/gap/process ms",
                  {p: [sorted(v)[math.ceil(p*runs/100)-1] for v in zip(*results)]
                   for p in (50, 95)}, flush=True)
    finally:
        if marker.read_text() == uid:
            for file in dbdir.iterdir():
                if file.name in ("workspace.json", "index.sqlite", "index.sqlite-wal", "index.sqlite-shm"):
                    file.unlink()
            dbdir.rmdir()
            marker.unlink()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--runs", type=int, default=20)
    parser.add_argument("--sizes", type=int, nargs="+", default=[100, 1000, 10000])
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as scratch:
        for size in args.sizes:
            sample(args.exe.resolve(), size, args.runs, Path(scratch).resolve())
