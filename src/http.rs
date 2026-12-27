//! Requêtes HTTPS par WinHTTP, sans bibliothèque de plus.
use crate::update::VERSION;
use crate::win::wide;
use core::ffi::c_void;
use windows::core::{Error, PCWSTR};
use windows::Win32::Networking::WinHttp::*;

#[derive(Debug)]
pub enum Fail {
    /// Adresse qui n'est pas en HTTPS, ou mal écrite.
    Address,
    Network(Error),
}

impl From<Error> for Fail {
    fn from(e: Error) -> Self {
        Self::Network(e)
    }
}

struct Handle(*mut c_void);

impl Handle {
    fn new(h: *mut c_void) -> Result<Self, Fail> {
        if h.is_null() { Err(Error::from_thread().into()) } else { Ok(Self(h)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Une demande en cours. Les poignées se ferment dans l'ordre : demande, serveur, session.
pub struct Request {
    r: Handle,
    _server: Handle,
    _session: Handle,
}

impl Request {
    pub fn new(verb: &str, url: &str) -> Result<Self, Fail> {
        let (secure, rest) = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
            (Some(r), _) => (true, r),
            (_, Some(r)) if cfg!(debug_assertions) => (false, r),
            _ => return Err(Fail::Address),
        };
        let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let (host, port) = match host.split_once(':') {
            Some((h, p)) => (h, p.parse().map_err(|_| Fail::Address)?),
            None => (host, if secure { 443 } else { 80 }),
        };
        let (agent, host, path, verb) = (wide(format!("rec/{VERSION}")), wide(host), wide(path), wide(verb));
        let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        unsafe {
            let s = Handle::new(WinHttpOpen(PCWSTR(agent.as_ptr()), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0))?;
            WinHttpSetTimeouts(s.0, 8000, 8000, 15000, 15000)?;
            let c = Handle::new(WinHttpConnect(s.0, PCWSTR(host.as_ptr()), port, 0))?;
            let r = Handle::new(WinHttpOpenRequest(c.0, PCWSTR(verb.as_ptr()), PCWSTR(path.as_ptr()), None, None, std::ptr::null(), flags))?;
            Ok(Self { r, _server: c, _session: s })
        }
    }

    /// Délai laissé à chaque envoi et à chaque réponse, en millisecondes.
    pub fn patience(&self, ms: i32) -> Result<(), Fail> {
        Ok(unsafe { WinHttpSetTimeouts(self.r.0, 8000, 8000, ms, ms) }?)
    }

    pub fn header(&self, name: &str, value: &str) -> Result<(), Fail> {
        let line: Vec<u16> = format!("{name}: {value}\r\n").encode_utf16().collect();
        Ok(unsafe { WinHttpAddRequestHeaders(self.r.0, &line, WINHTTP_ADDREQ_FLAG_ADD) }?)
    }

    /// Envoie la demande, qui annonce `body` octets à écrire ensuite.
    pub fn send(&self, body: u32) -> Result<(), Fail> {
        Ok(unsafe { WinHttpSendRequest(self.r.0, None, None, 0, body, 0) }?)
    }

    pub fn write(&self, mut d: &[u8]) -> Result<(), Fail> {
        while !d.is_empty() {
            let mut n = 0;
            unsafe { WinHttpWriteData(self.r.0, Some(d.as_ptr().cast()), d.len() as u32, &mut n) }?;
            d = &d[n as usize..];
        }
        Ok(())
    }

    /// Attend la réponse et donne son code.
    pub fn answer(&self) -> Result<u32, Fail> {
        let (mut code, mut n) = (0u32, 4u32);
        let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
        unsafe {
            WinHttpReceiveResponse(self.r.0, std::ptr::null_mut())?;
            WinHttpQueryHeaders(self.r.0, what, None, Some((&raw mut code).cast()), &mut n, std::ptr::null_mut())?;
        }
        Ok(code)
    }

    /// Suite de la réponse ; zéro à la fin.
    pub fn read(&self, buf: &mut [u8]) -> Result<usize, Fail> {
        let mut n = 0;
        unsafe { WinHttpReadData(self.r.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n) }?;
        Ok(n as usize)
    }
}
