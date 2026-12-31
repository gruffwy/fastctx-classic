"""Exercise the shipped Windows binary as an MCP client, with an isolated home."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import threading
import time


def check(condition, detail):
    if not condition:
        raise RuntimeError(detail)


class Session:
    def __init__(self, exe, directory, env):
        self.process = subprocess.Popen(
            [exe, "serve", "--enable-shell"], cwd=directory, env=env,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            text=True, encoding="utf-8",
        )
        self.seq = 0

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.process.stdin.close()
        try:
            code = self.process.wait(timeout=15)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
            raise
        finally:
            self.process.stdout.close()
        check(code == 0, f"proxy exited {code}")

    def request(self, method, params):
        self.seq += 1
        payload = {"jsonrpc": "2.0", "method": method, "params": params}
        if method != "notifications/initialized":
            payload["id"] = self.seq
        self.process.stdin.write(json.dumps(payload) + "\n")
        self.process.stdin.flush()
        if "id" not in payload:
            return
        for line in self.process.stdout:
            reply = json.loads(line)
            if reply.get("id") == self.seq:
                check("error" not in reply, reply)
                return reply["result"]
        raise RuntimeError(f"MCP closed during {method}")

    def initialize(self, version):
        init = self.request("initialize", {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "classic-smoke", "version": "1"},
        })
        check(init["serverInfo"]["version"] == version, init["serverInfo"])
        self.request("notifications/initialized", {})
        tools = self.request("tools/list", {})["tools"]
        expected = {"inspect_local_file", "glob", "grep", "replace", "run",
                    "run_background", "job_list", "job_output", "job_kill", "job_search"}
        check(len(tools) == 10 and {t["name"] for t in tools} == expected, "tool list changed")
        check(self.request("resources/list", {})["resources"] == [], "resources")
        check(self.request("resources/templates/list", {})["resourceTemplates"] == [], "templates")

    def call(self, name, **arguments):
        result = self.request("tools/call", {"name": name, "arguments": arguments})
        check(not result.get("isError"), result)
        return "\n".join(item["text"] for item in result["content"])


def probe_idle(exe, version, workdir, env, seconds):
    """Keep the original stdio pipes silent, then make grep the first request."""
    source = workdir / "smoke-windows.py"
    with Session(exe, workdir, env) as client:
        # Bound a stalled handshake or response without restarting a dead proxy.
        timer = threading.Timer(seconds + 90, client.process.kill)
        timer.start()
        try:
            client.initialize(version)
            before = client.call("inspect_local_file", file_path=str(source), limit=1)
            check("Exercise the shipped" in before, before)
            pid = client.process.pid
            print(json.dumps({"version": version, "pid": pid, "idle_seconds": seconds,
                              "started": time.strftime("%Y-%m-%dT%H:%M:%S%z")}), flush=True)
            start = time.monotonic()
            time.sleep(seconds)
            elapsed = time.monotonic() - start
            check(client.process.poll() is None, "proxy exited while idle")
            resume = time.perf_counter()
            match = client.call("grep", path=str(source), pattern="^class Session:",
                                output_mode="content")
            latency = time.perf_counter() - resume
            check("class Session:" in match, match)
            after = client.call("inspect_local_file", file_path=str(source), limit=1)
            check(after == before, after)
            output = client.call("run", command="printf resumed", login_shell=False)
            check(output.startswith("resumed") and "exited 0" in output, output)
            print(json.dumps({"pid": pid, "elapsed_seconds": round(elapsed, 3),
                              "first_grep_ms": round(latency * 1000, 2),
                              "read": True, "run": True}), flush=True)
        finally:
            timer.cancel()


def exercise(exe, version, duration, home, idle_seconds):
    base = home / "文件 测试"
    base.mkdir()
    env = {k: os.environ[k] for k in (
        "SystemRoot", "WINDIR", "COMSPEC", "PATHEXT", "OS", "PATH", "ProgramData",
        "ProgramFiles", "ProgramFiles(x86)", "PROCESSOR_ARCHITECTURE", "SystemDrive",
        "NUMBER_OF_PROCESSORS", "PUBLIC"
    ) if k in os.environ}
    for key, path in {
        "USERPROFILE": ".", "HOME": ".", "APPDATA": "roaming", "LOCALAPPDATA": "local",
        "TEMP": "tmp", "TMP": "tmp", "CODEX_HOME": ".codex", "XDG_CONFIG_HOME": "config",
        "XDG_CACHE_HOME": "cache", "XDG_STATE_HOME": "state",
    }.items():
        (home / path).mkdir(exist_ok=True)
        env[key] = str(home / path)
    env.update(HOMEDRIVE=home.drive, HOMEPATH=str(home)[len(home.drive):],
               USERNAME="classic-smoke", POWERSHELL_TELEMETRY_OPTOUT="1",
               POWERSHELL_UPDATECHECK="Off", LANG="en_US.UTF-8")
    workdir = Path(__file__).resolve().parent
    if idle_seconds:
        probe_idle(exe, version, workdir, env, idle_seconds)
        return
    env["FASTCTX_TEST_RUNTIME_IDLE_MS"] = "500"
    fixture = base / "审图.java"
    fixture.write_bytes("class A {}\r\n// 结构审查\r\n".encode("gbk"))
    empty = base / "empty.txt"
    empty.touch()
    # Windows holds the control center's working directory open during idle
    # shutdown. Keep that directory outside the disposable fixture tree.
    with Session(exe, workdir, env) as first:
        first.initialize(version)
        found = first.call("glob", pattern=["*.java"], path=str(base))
        check(fixture.name in found, found)
        read = first.call("inspect_local_file", file_path=str(fixture), encoding="gbk")
        check("结构审查" in read, read)
        found = first.call("grep", pattern="结构审查", path=str(base),
                           output_mode="content", fallback_encoding="gbk")
        check("结构审查" in found, found)
        if version != "0.2.6":
            read = first.call("inspect_local_file", file_path=str(empty))
            check("Complete" in read, read)
        echo = first.call("run", command="printf 'classic-ok\\n'", login_shell=False)
        check("classic-ok" in echo, echo)
        filtered = first.call("run", command="printf 'before\\nERROR 42\\nafter\\n'; exit 7",
                              filter="ERROR", save_output=True, login_shell=False)
        check("> 2: ERROR 42" in filtered and "exited 7" in filtered and "before" not in filtered, filtered)
        saved = re.search(r"^Log file: (.+)$", filtered, re.MULTILINE)
        check(saved, filtered)
        found = first.call("grep", path=saved[1], pattern="^before$", output_mode="content")
        check("before" in found, found)
        read = first.call("inspect_local_file", file_path=saved[1], offset=3, limit=1)
        check("3\tafter" in read, read)
        command = (
            "pwsh.exe -NoLogo -NoProfile -NonInteractive -Command '"
            f"1..12 | ForEach-Object {{ Write-Output tick_$_; Start-Sleep -Milliseconds {duration * 1000 // 12} }}; "
            "Write-Output done_classic; exit 7'"
        )
        started = first.call("run_background", command=command, cwd=str(base), login_shell=False)
        match = re.search(r"\b(j-[a-z0-9]+)\b", started)
        check(match, started)
        job = match[1]
        mid = first.call("job_output", job_id=job, after_seq=0, wait_ms=5000)
        check("tick_1" in mid and "running" in mid, mid)
    with Session(exe, workdir, env) as second:
        second.initialize(version)
        listed = second.call("job_list", status="all")
        check(job in listed, listed)
        end = time.monotonic() + duration + 30
        while time.monotonic() < end:
            log = second.call("job_output", job_id=job, after_seq=0, wait_ms=500)
            if "exited 7" in log:
                break
            time.sleep(0.5)
        check("exited 7" in log and "done_classic" in log, log)
        check(re.findall(r"(?m)^tick_(\d+)\r?$", log) == [str(i) for i in range(1, 13)], log)
        output = home / ".fastctx" / "jobs" / job / "output.log"
        check(output.is_file(), "job did not use the isolated user profile")
        check(output.read_text(encoding="utf-8").splitlines() == [
            *(f"tick_{i}" for i in range(1, 13)), "done_classic"
        ], "on-disk job log differs")
        found = second.call("job_search", job_id=job, pattern=r"^tick_([12])$",
                            context=0, limit=1)
        check("> 1: tick_1" in found and "after_seq=1" in found, found)
        found = second.call("job_search", job_id=job, pattern=r"^tick_([12])$",
                            context=0, after_seq=1)
        check("> 2: tick_2" in found and "> 1: tick_1" not in found, found)
        print(json.dumps({"version": version, "tools": 10, "gbk": True, "job": job,
                          "job_search": True,
                          "reconnected": True, "ticks": 12, "exit": 7, "seconds": duration}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("version")
    parser.add_argument("--seconds", type=int, default=12, choices=range(6, 121), metavar="6..120")
    parser.add_argument("--idle-seconds", type=int, choices=range(1, 86401), metavar="1..86400",
                        help="Run only the same-connection idle probe, without test overrides")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="classic-mcp-") as directory:
        exercise(args.exe.resolve(strict=True), args.version, args.seconds,
                 Path(directory), args.idle_seconds)
        time.sleep(2)
