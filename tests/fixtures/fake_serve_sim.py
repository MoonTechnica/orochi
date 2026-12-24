#!/usr/bin/env python3
"""A stand-in for serve-sim: the CLI the broker-less MCP server runs, and the helper it starts
(an HTTP accessibility tree and a WebSocket that logs the touches it is sent)."""
import base64, hashlib, json, os, socket, subprocess, sys, threading, time

D = os.environ["FAKE_SIM_DIR"]
A = sys.argv[1:]


def log(entry):
    with open(os.path.join(D, "serve.log"), "a") as f:
        f.write(json.dumps(entry) + "\n")


TREE = [{"type": "Application", "role_description": "application", "enabled": True,
         "AXLabel": "Demo", "AXUniqueId": None, "AXValue": None,
         "frame": {"x": 0, "y": 0, "width": 400, "height": 800},
         "children": [
             {"type": "Button", "role_description": "button", "enabled": True, "AXLabel": "Sign in",
              "AXUniqueId": "signIn", "AXValue": None, "children": [],
              "frame": {"x": 100, "y": 400, "width": 200, "height": 40}},
             {"type": "TextField", "role_description": "text field", "enabled": True, "AXLabel": "Username",
              "AXUniqueId": None, "AXValue": "alice", "children": [],
              "frame": {"x": 20, "y": 100, "width": 360, "height": 40}},
             {"type": "Group", "role_description": "group", "enabled": True, "AXLabel": None,
              "AXUniqueId": None, "AXValue": None, "children": [],
              "frame": {"x": 0, "y": 0, "width": 400, "height": 50}},
         ]}]


def serve(port, udid):
    srv = socket.socket(); srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", port)); srv.listen(8)

    # A test ends without telling its helper: it goes with the test's folder.
    def leave():
        while os.path.isdir(D):
            time.sleep(1)
        os._exit(0)
    threading.Thread(target=leave, daemon=True).start()

    def handle(c):
        data = b""
        while b"\r\n\r\n" not in data:
            chunk = c.recv(4096)
            if not chunk:
                return
            data += chunk
        head = data.decode()
        if "Upgrade: websocket" in head:
            key = [l.split(": ")[1] for l in head.split("\r\n") if l.startswith("Sec-WebSocket-Key")][0]
            accept = base64.b64encode(hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()).digest()).decode()
            c.sendall(("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: " + accept + "\r\n\r\n").encode())
            while True:
                h = c.recv(2)
                if len(h) < 2:
                    return
                op, ln = h[0] & 0xF, h[1] & 0x7F
                if ln == 126:
                    ln = int.from_bytes(c.recv(2), "big")
                mask = c.recv(4)
                body = b""
                while len(body) < ln:
                    body += c.recv(ln - len(body))
                body = bytes(b ^ mask[i % 4] for i, b in enumerate(body))
                if op == 8:
                    return
                log({"ws": body[0], "msg": json.loads(body[1:])})
        elif ("/helper/%s/ax" % udid) in head.split("\r\n")[0]:
            body = json.dumps(TREE).encode()
            c.sendall(b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n" + body)
        elif ("/helper/%s/stream.mjpeg" % udid) in head.split("\r\n")[0]:
            import time
            c.sendall(b"HTTP/1.0 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=frame\r\n\r\n")
            n = 0
            try:
                while True:
                    n += 1
                    jpeg = b"\xff\xd8picture %d\xff\xd9" % n
                    c.sendall(b"--frame\r\nContent-Type: image/jpeg\r\nContent-Length: %d\r\n\r\n" % len(jpeg) + jpeg + b"\r\n")
                    time.sleep(0.05)
            except OSError:
                pass
        else:
            c.sendall(b"HTTP/1.0 404 Not Found\r\n\r\nNot found")
        c.close()

    while True:
        conn, _ = srv.accept()
        threading.Thread(target=handle, args=(conn,), daemon=True).start()


def state_path(udid):
    return os.path.join(D, "helper-%s.json" % udid)


def free_port():
    s = socket.socket(); s.bind(("127.0.0.1", 0)); p = s.getsockname()[1]; s.close(); return p


if A[:1] == ["--serve"]:
    serve(int(A[1]), A[2])
    sys.exit(0)

log({"cli": A})
udid = A[-1] if A and not A[-1].startswith("-") else None
if "--list" in A:
    p = state_path(udid) if udid else None
    if p and os.path.exists(p):
        s = json.load(open(p))
        print(json.dumps({"running": True, "url": s["url"], "wsUrl": s["wsUrl"], "device": udid, "pid": s["pid"]}))
    else:
        print(json.dumps({"running": False}))
elif "--detach" in A:
    port = free_port()
    proc = subprocess.Popen([sys.executable, __file__, "--serve", str(port), udid], start_new_session=True,
                            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    s = {"url": "http://127.0.0.1:%d" % port, "wsUrl": "ws://127.0.0.1:%d/helper/%s/ws" % (port, udid), "pid": proc.pid}
    json.dump(s, open(state_path(udid), "w"))
    import time; time.sleep(0.3)
    print(json.dumps({**s, "port": port, "device": udid}))
elif "--kill" in A:
    p = state_path(udid)
    if os.path.exists(p):
        import signal
        try:
            os.kill(json.load(open(p))["pid"], signal.SIGTERM)
        except OSError:
            pass
        os.remove(p)
    print(json.dumps({"disconnected": True, "device": udid}))
elif A[0] in ("button", "rotate", "type"):
    # Like the real CLI, these only talk to a helper that is already running.
    d = A[A.index("-d") + 1] if "-d" in A else A[-1]
    if not os.path.exists(state_path(d)):
        print("No serve-sim server running. Run `serve-sim` first.", file=sys.stderr)
        sys.exit(1)
else:
    sys.exit(2)
