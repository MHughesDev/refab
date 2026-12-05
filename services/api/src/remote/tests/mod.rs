//! The remote link's tests: the knock gate on its own, the pieces (keys,
//! TLS, network IDs, remote access per phone), and the whole server over
//! real sockets on loopback, a phone reaching it through a simulated NAT.

mod gate;
mod harness;
mod link;
mod pairing;
mod units;
