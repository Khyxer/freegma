"""Minimal MCP stdio client for testing.

Usage: python3 -I scripts/dev/mcp_client.py ./target/release/fg mcp --live -- calls.json
calls.json = [["tool_name", {args}], ...]. Waits for the live socket if needed.
"""
import json, subprocess, sys
sep = sys.argv.index('--')
cmd, calls = sys.argv[1:sep], json.load(open(sys.argv[sep+1]))
p = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
def send(msg):
    p.stdin.write(json.dumps(msg) + "\n"); p.stdin.flush()
def recv():
    return json.loads(p.stdout.readline())
import os, time
from pathlib import Path
sock = Path(os.environ.get("XDG_RUNTIME_DIR","/tmp"))/"freegma"/"live.sock"
for _ in range(100):
    if sock.exists(): break
    time.sleep(0.1)
send({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"claude-code","version":"1"}}})
init = recv()["result"]
print("server:", init["serverInfo"]["name"], "| protocol", init["protocolVersion"], "| instructions", len(init.get("instructions","")), "chars")
send({"jsonrpc":"2.0","method":"notifications/initialized"})
send({"jsonrpc":"2.0","id":1,"method":"tools/list"})
tools = recv()["result"]["tools"]
print("tools:", ", ".join(t["name"] for t in tools))
schema_size = len(json.dumps(tools))
print("tools/list size:", schema_size, "bytes")
for i, (name, args) in enumerate(calls, start=2):
    send({"jsonrpc":"2.0","id":i,"method":"tools/call","params":{"name":name,"arguments":args}})
    r = recv()
    res = r.get("result", r.get("error"))
    print(f"--- {name} {'ERROR' if res.get('isError') else ''}")
    for c in res.get("content", []):
        if c["type"] == "text": print(c["text"][:1500])
        elif c["type"] == "image": print(f"[image {c['mimeType']} {len(c['data'])} b64 chars]")
    if "message" in res: print(res)
p.stdin.close(); p.wait(timeout=5)
