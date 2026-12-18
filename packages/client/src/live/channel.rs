use std::{
    io::{self, Read, Write},
    net::TcpStream,
};

pub(super) struct Channel {
    pub tcp: TcpStream,
    pub tls: Option<rustls::ClientConnection>,
    pub _link: Option<std::sync::Arc<crate::connection::Link>>,
}

impl Read for Channel {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
        match &mut self.tls {
            Some(tls) => rustls::Stream::new(tls, &mut self.tcp).read(data),
            None => self.tcp.read(data),
        }
    }
}

impl Write for Channel {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        match &mut self.tls {
            Some(tls) => rustls::Stream::new(tls, &mut self.tcp).write(data),
            None => self.tcp.write(data),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.tls {
            Some(tls) => rustls::Stream::new(tls, &mut self.tcp).flush(),
            None => self.tcp.flush(),
        }
    }
}
