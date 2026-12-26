"""Sends the same letters through several desks and compares what comes back: python3 same.py NAME=HOST:PORT ..."""
import re, socket, sys
H = b"Host: x\r\n"; C = b"Connection: close\r\n"
LETTERS = {
    "an ordinary letter": b"GET /k HTTP/1.1\r\n" + H + C + b"\r\n",
    "HEAD": b"HEAD /k HTTP/1.1\r\n" + H + C + b"\r\n",
    "a page that isn't there": b"GET /nothing HTTP/1.1\r\n" + H + C + b"\r\n",
    "two letters at once": b"GET /k HTTP/1.1\r\n" + H + b"\r\nGET /k HTTP/1.1\r\n" + H + C + b"\r\n",
    "HTTP/1.0 without a host": b"GET /k HTTP/1.0\r\n\r\n",
    "no host": b"GET /k HTTP/1.1\r\n" + C + b"\r\n",
    "two hosts": b"GET /k HTTP/1.1\r\n" + H + b"Host: y\r\n" + C + b"\r\n",
    "a length and chunks": b"GET /k HTTP/1.1\r\n" + H + C + b"Content-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
    "two different lengths": b"GET /k HTTP/1.1\r\n" + H + C + b"Content-Length: 5\r\nContent-Length: 6\r\n\r\nhello",
    "the same length twice": b"GET /k HTTP/1.1\r\n" + H + C + b"Content-Length: 5\r\nContent-Length: 5\r\n\r\nhello",
    "a length of +5": b"GET /k HTTP/1.1\r\n" + H + C + b"Content-Length: +5\r\n\r\nhello",
    "a gap before the colon": b"GET /k HTTP/1.1\r\n" + H + C + b"X-Mine : 1\r\n\r\n",
    "a folded line": b"GET /k HTTP/1.1\r\n" + H + C + b"X-Mine: 1\r\n  2\r\n\r\n",
    "xchunked": b"GET /k HTTP/1.1\r\n" + H + C + b"Transfer-Encoding: xchunked\r\n\r\n0\r\n\r\n",
    "a zero byte": b"GET /k HTTP/1.1\r\n" + H + C + b"X-Mine: a\0b\r\n\r\n",
    "a very long field": b"GET /k HTTP/1.1\r\n" + H + C + b"X-Mine: " + b"a" * 70000 + b"\r\n\r\n",
    "nonsense": b"hello\r\n\r\n",
}
def ask(addr, letter):
    host, port = addr.rsplit(":", 1); out = b""
    s = socket.create_connection((host, int(port)), timeout=5); s.settimeout(3)
    try:
        s.sendall(letter)
        while d := s.recv(65536): out += d
    except TimeoutError: return "waits"
    except OSError: pass
    codes = re.findall(rb"HTTP/1\.[01] (\d+)", out)
    return b" ".join(codes).decode() or "hangs up"
desks = [a.split("=") for a in sys.argv[1:]]; differ = 0
print(f"{'':<26}" + "".join(f"{n:<10}" for n, _ in desks))
for name, letter in LETTERS.items():
    got = [ask(a, letter) for _, a in desks]; differ += len(set(got)) > 1
    print(f"{name:<26}" + "".join(f"{g:<10}" for g in got) + ("" if len(set(got)) == 1 else "  *"))
print(f"{len(LETTERS)} letters, {differ} answered differently")
