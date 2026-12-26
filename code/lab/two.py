"""Two desks, and one of them fails: python3 two.py ADDRESS1 ADDRESS2 same | one | both
same: does a slip from one desk lead to the same server at the other? one, both: 12 s of visits, by visitors who know one address or both."""
import collections, http.client, re, sys, threading, time
A, B, what = sys.argv[1:4]; PORT = 7600
def ask(addr, slip=None):
    c = http.client.HTTPConnection(addr, PORT, timeout=1)
    try:
        c.request("GET", "/", headers={"Cookie": slip} if slip else {}); r = c.getresponse()
        return r.status, r.read().decode(), r.headers.get("Set-Cookie", "").split(";")[0]
    finally: c.close()
if what == "same":
    right, who = 0, collections.Counter()
    for _ in range(300):
        _, name, slip = ask(A); right += ask(B, slip)[1] == name; who[name] += 1
    print(f"300 slips from the first desk: {right} lead to the same server at the second"); print(dict(sorted(who.items()))); sys.exit()
begin = time.time(); log = []
def visitor(n):
    k = n
    while time.time() - begin < 12:
        t = time.time(); ok = False; k += 1
        order = [A] if what == "one" else [A, B] if k % 2 else [B, A]
        for addr in order:
            try: ok = ask(addr)[0] == 200
            except OSError: continue
            if ok: break
        log.append((t - begin, time.time() - t, ok)); time.sleep(0.02)
all_ = [threading.Thread(target=visitor, args=(n,)) for n in range(20)]
[t.start() for t in all_]; [t.join() for t in all_]
for name, a, b in (("both desks are there", 0, 4), ("the first is gone", 5, 12)):
    part = [(d, ok) for t, d, ok in log if a <= t < b]; times = sorted(d for d, _ in part)
    print(f"{name:<22} {len(part)} visits, {sum(not ok for _, ok in part)} without an answer, half within {times[len(times)//2]*1000:.0f} ms, slowest {times[-1]*1000:.0f} ms")
