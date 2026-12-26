# A Load Balancer from Scratch in Rust: the code

This is the code for the book **A Load Balancer from Scratch in Rust: Layer 4 and Layer 7, traffic in and traffic out**, by Shashank Mohan Jain.

The program is called **usher**. It passes on connections (Layer 4) or reads HTTP/1.1 and HTTP/2, with or without TLS (Layer 7), and it can also look after the way out as a forward proxy. It has its own event loop on epoll and kqueue, five ways of choosing a server, health checks, retries, a Maglev table, cookies, rules, limits, timeouts, a queue, an access log, and settings that can be changed while it runs.

It uses two outside crates, `libc` and `rustls`. **It is for learning.** For traffic that you depend on, take nginx, HAProxy or Envoy.

## Try it

You need git and Rust from [rustup](https://rustup.rs). The program was tested on macOS on an Apple M-series Mac, and on Ubuntu Linux.

```
git clone https://github.com/allthingssecurity/load-balancer-from-scratch-in-rust.git
cd load-balancer-from-scratch-in-rust/code
cargo run -q -- ill
```

| Command | What you see |
|---|---|
| `queue` | why one queue for four is better than four queues |
| `try-pass` | the first desk, with threads |
| `crowd 1000 [threads]` | a thousand visitors at once |
| `slow` | a visitor who doesn't read |
| `turns 3 1 1`, `choices`, `share turns\|chance\|two\|least` | ways of choosing |
| `ill [careless]` | a server fails and comes back |
| `moved` | who has to move when a server leaves |
| `letters`, `smuggle`, `drawer` | Layer 7: rules, strictness, open lines |
| `streams` | HTTP/1.1 and HTTP/2 |
| `calls`, `ports` | the way out |
| `rush open\|limits`, `change` | too many visitors, and new settings |
| `run FILE` | a desk with your own settings |

`lab/` has the scripts for the comparison with nginx and HAProxy. The numbers from the book are in `results/`.

## One tag for each chapter

`git checkout ch05` gives the code as it stands at the end of chapter 5.

| Tag | Chapter | What is new |
|---|---|---|
| `ch01` | One doctor isn't enough | queues on paper |
| `ch02` | Pass it on | two threads for each visitor |
| `ch03` | Joan never waits | the event loop |
| `ch04` | Who's next? | settings, teams, four ways of choosing |
| `ch05` | A doctor falls ill | health checks, asking somebody else, resting |
| `ch06` | The same doctor again | the Maglev table |
| `ch07` | Reading the letter | HTTP/1.1, rules, cookies, open lines |
| `ch08` | Sealed letters | TLS and HTTP/2 |
| `ch09` | The way out | the forward proxy |
| `ch10` | Too many at once | queue, limits, clocks, new settings |
| `ch11` | Next to nginx | the comparison, two desks |

The code has the MIT licence, see `LICENSE`.
