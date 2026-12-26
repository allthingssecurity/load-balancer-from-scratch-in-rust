//! Sealed lines. The sealing itself does a library, rustls; we carry the
//! bytes to it and away from it.
use crate::line::{ROOM, SHOVEL, Tray, later};
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{ServerConfig, ServerConnection};
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::net::TcpStream;
use std::sync::Arc;

/// One certificate for each name. Whoever asks for none of them, or for
/// no name at all, is shown the first one.
#[derive(Debug)]
struct Names(Vec<(String, Arc<CertifiedKey>)>);

impl ResolvesServerCert for Names {
    fn resolve(&self, hello: ClientHello) -> Option<Arc<CertifiedKey>> {
        let asked = hello.server_name().unwrap_or("");
        let fits = self.0.iter().find(|(n, _)| n.eq_ignore_ascii_case(asked));
        fits.or(self.0.first()).map(|(_, key)| key.clone())
    }
}

/// For each name a folder with cert.pem and key.pem.
pub fn open(
    all: &[(&str, &str)],
) -> std::result::Result<Arc<ServerConfig>, String> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let mut names = vec![];
    for (name, folder) in all {
        let say = |e: String| format!("seal {name}: {e}");
        let certs = CertificateDer::pem_file_iter(format!("{folder}/cert.pem"))
            .and_then(|all| all.collect::<std::result::Result<Vec<_>, _>>())
            .map_err(|e| say(e.to_string()))?;
        let key = PrivateKeyDer::from_pem_file(format!("{folder}/key.pem"))
            .map_err(|e| say(e.to_string()))?;
        let key = CertifiedKey::from_der(certs, key, &provider)
            .map_err(|e| say(e.to_string()))?;
        names.push((name.to_string(), Arc::new(key)));
    }
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(Names(names)));
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

/// Like `Line::fill`: sealed bytes in at one end, open ones out at the other.
pub fn fill(
    seal: &mut ServerConnection,
    sock: &mut TcpStream,
    input: &mut Tray,
    can_read: &mut bool,
    ended: &mut bool,
) -> Result<bool> {
    let mut moved = false;
    loop {
        while !input.is_full() && !*ended {
            let dug = SHOVEL.with_borrow_mut(|shovel| {
                let n = seal.reader().read(shovel)?;
                input.put(&shovel[..n]);
                Ok(n)
            });
            match dug {
                Ok(0) => *ended = true,
                Ok(_) => {}
                Err(e) if later(&e) => break,
                Err(e) => return Err(e),
            }
            moved = true;
        }
        if !*can_read || *ended || input.is_full() {
            return Ok(moved);
        }
        match seal.read_tls(sock) {
            Ok(0) => *ended = true,
            Ok(_) => {
                seal.process_new_packets().map_err(Error::other)?;
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if later(&e) => {
                *can_read = false;
                continue;
            }
            Err(e) => return Err(e),
        }
        moved = true;
    }
}

/// Like `Line::flush`: open bytes in, sealed ones out.
pub fn flush(
    seal: &mut ServerConnection,
    sock: &mut TcpStream,
    output: &mut Tray,
    can_write: &mut bool,
) -> Result<bool> {
    let mut moved = false;
    loop {
        if !seal.wants_write() && !output.is_empty() {
            let n = output.rest().len().min(ROOM);
            seal.writer().write_all(&output.rest()[..n])?;
            output.take(n);
            moved = true;
        }
        if !seal.wants_write() || !*can_write {
            return Ok(moved);
        }
        match seal.write_tls(sock) {
            Ok(_) => moved = true,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if later(&e) => *can_write = false,
            Err(e) => return Err(e),
        }
    }
}
