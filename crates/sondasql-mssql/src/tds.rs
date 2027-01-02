//! The connection of the TDS protocol: opening it (with TLS inside of TDS
//! packets, or around all of them in strict mode), logging in, sending
//! batches and reading the answer bit by bit. The messages themselves come
//! from `tds-protocol`; the cells are read in [`crate::value`].

use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{ready, Context, Poll};
use std::time::Duration;

use bytes::{Buf, BufMut, Bytes, BytesMut};
use sondasql_core::{ConnectParams, Error, TlsMode};
use tds_protocol::login7::Login7;
use tds_protocol::packet::{PacketHeader, PacketStatus, PacketType};
use tds_protocol::prelogin::{EncryptionLevel, PreLogin};
use tds_protocol::token::{EnvChange, EnvChangeType, EnvChangeValue, ServerError, ServerInfo};
use tds_protocol::version::TdsVersion;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf, ReadHalf, WriteHalf};
use tokio::net::{TcpStream, UdpSocket};

use crate::tls;

const HEADER: usize = 8;
/// The size of packets asked for; servers send up to 32 KB unencrypted.
const PACKET_SIZE: u32 = 8192;
/// Where the SQL Server Browser listens.
const BROWSER_PORT: u16 = 1434;
const BROWSER_TIMEOUT: Duration = Duration::from_secs(3);

pub(crate) trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// The TLS handshake of TDS 7 travels in pre-login packets; afterwards the
/// records stand alone.
struct Wrapped {
    tcp: TcpStream,
    handshake: bool,
    /// Handshake bytes that wait for their packet.
    out: BytesMut,
    /// A packet being sent.
    sending: BytesMut,
    header: [u8; HEADER],
    header_read: usize,
    /// What is left of the packet being read.
    left: usize,
}

impl Wrapped {
    fn new(tcp: TcpStream) -> Self {
        Self {
            tcp,
            handshake: true,
            out: BytesMut::new(),
            sending: BytesMut::new(),
            header: [0; HEADER],
            header_read: 0,
            left: 0,
        }
    }

    fn poll_send(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.sending.is_empty() && !self.out.is_empty() {
            let payload = self.out.split();
            packet(
                &mut self.sending,
                PacketType::PreLogin,
                &payload,
                true,
                PacketStatus::END_OF_MESSAGE,
                1,
            );
        }
        while !self.sending.is_empty() {
            let n = ready!(Pin::new(&mut self.tcp).poll_write(cx, &self.sending))?;
            if n == 0 {
                return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
            }
            self.sending.advance(n);
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncRead for Wrapped {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if !this.handshake {
            return Pin::new(&mut this.tcp).poll_read(cx, buf);
        }
        while this.left == 0 {
            let mut header = ReadBuf::new(&mut this.header[this.header_read..]);
            ready!(Pin::new(&mut this.tcp).poll_read(cx, &mut header))?;
            let n = header.filled().len();
            if n == 0 {
                return Poll::Ready(Ok(()));
            }
            this.header_read += n;
            if this.header_read == HEADER {
                this.header_read = 0;
                let length = u16::from_be_bytes([this.header[2], this.header[3]]);
                this.left = usize::from(length).saturating_sub(HEADER);
            }
        }
        let want = this.left.min(buf.remaining());
        let mut part = buf.take(want);
        ready!(Pin::new(&mut this.tcp).poll_read(cx, &mut part))?;
        let n = part.filled().len();
        // `buf` does not know yet what `part` read into it.
        let filled = part.filled().to_vec();
        buf.put_slice(&filled);
        this.left -= n;
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Wrapped {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if !this.handshake {
            return Pin::new(&mut this.tcp).poll_write(cx, data);
        }
        this.out.put_slice(data);
        Poll::Ready(Ok(data.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        ready!(this.poll_send(cx))?;
        Pin::new(&mut this.tcp).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().tcp).poll_shutdown(cx)
    }
}

/// Appends one packet to `out`.
fn packet(
    out: &mut BytesMut,
    kind: PacketType,
    payload: &[u8],
    last: bool,
    status: PacketStatus,
    id: u8,
) {
    let status = if last { status } else { PacketStatus::NORMAL };
    let length = u16::try_from(payload.len() + HEADER).unwrap_or(u16::MAX);
    PacketHeader::new(kind, status, length)
        .with_packet_id(id)
        .encode(out);
    out.put_slice(payload);
}

/// A message as packets of at most `size` bytes.
fn packets(kind: PacketType, message: &[u8], size: usize) -> BytesMut {
    let room = size - HEADER;
    let count = message.len().div_ceil(room).max(1);
    let mut out = BytesMut::with_capacity(message.len() + count * HEADER);
    for k in 0..count {
        let part = &message[k * room..message.len().min((k + 1) * room)];
        // Packets are numbered from 1, modulo 256.
        #[allow(clippy::cast_possible_truncation)]
        let id = (k + 1) as u8;
        packet(
            &mut out,
            kind,
            part,
            k + 1 == count,
            PacketStatus::END_OF_MESSAGE,
            id,
        );
    }
    out
}

/// Whether a request runs, and whether its cancel was sent.
#[derive(Debug, Default, Clone, Copy)]
struct Request {
    running: bool,
    attention: bool,
}

/// The sending side, shared with whoever cancels.
pub(crate) struct Sender {
    writer: tokio::sync::Mutex<WriteHalf<Box<dyn Stream>>>,
    request: Mutex<Request>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Sender {
    /// Asks the server to stop the running request (the "attention" of the
    /// protocol), which needs no permission. Nothing happens without one.
    pub(crate) async fn cancel(&self) -> io::Result<()> {
        let mut writer = self.writer.lock().await;
        {
            let mut request = lock(&self.request);
            if !request.running || request.attention {
                return Ok(());
            }
            request.attention = true;
        }
        writer
            .write_all(&packets(PacketType::Attention, &[], PACKET_SIZE as usize))
            .await?;
        writer.flush().await
    }
}

/// What the server tells of a request besides rows.
#[derive(Debug, Clone)]
pub(crate) enum Note {
    Error(ServerError),
    Info(ServerInfo),
}

/// How a statement, a statement of a procedure, or a procedure ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Done {
    /// Its rows, if it counted some.
    pub rows: Option<u64>,
    pub command: u16,
    pub error: bool,
    pub attention: bool,
    /// Another result follows.
    pub more: bool,
}

impl Done {
    pub(crate) const SIZE: usize = 12;

    pub(crate) fn read(mut data: &[u8]) -> Self {
        let status = data.get_u16_le();
        let command = data.get_u16_le();
        let rows = data.get_u64_le();
        Done {
            rows: (status & 0x10 != 0).then_some(rows),
            command,
            error: status & 0x102 != 0,
            attention: status & 0x20 != 0,
            more: status & 0x01 != 0,
        }
    }
}

/// An open TDS connection.
pub(crate) struct Tds {
    reader: ReadHalf<Box<dyn Stream>>,
    pub(crate) sender: Arc<Sender>,
    /// Bytes as they came, maybe less than a packet.
    raw: BytesMut,
    /// The contents of the packets, not read yet.
    data: BytesMut,
    /// The message ends with what is in `data`.
    ended: bool,
    /// The last bytes of the message: its last token says whether a cancel
    /// was heard.
    tail: [u8; 1 + Done::SIZE],
    packet_size: usize,
    /// The open transaction, by the server's number.
    pub(crate) transaction: u64,
    pub(crate) database: String,
    /// The connection broke.
    pub(crate) broken: bool,
}

const CLOSED: &str = "the server closed the connection";

impl Tds {
    /// Opens the connection to `params` and logs in.
    pub(crate) async fn open(
        params: &ConnectParams,
        database: &str,
    ) -> Result<(Self, Vec<ServerInfo>), Error> {
        let (host, instance) = split_host(&params.host);
        let mut host = host.to_owned();
        let mut port = params.port;
        // Through an SSH tunnel the host is this computer and the port the
        // tunnel's: there is no browser to ask.
        if let (Some(instance), None) = (instance, &params.tls_host) {
            port = browse(&host, instance, &params.address()).await?;
        }
        // A server can send the client on to another one, once.
        for _ in 0..2 {
            let (mut tds, infos) = match Self::open_at(params, &host, port, database).await? {
                Opened::Ready(tds, infos) => (*tds, infos),
                Opened::Elsewhere(to, at) => {
                    host = to;
                    port = at;
                    continue;
                }
            };
            tds.broken = false;
            return Ok((tds, infos));
        }
        Err(Error::Connect {
            address: params.address(),
            message: "the server sends the connection to another server again and again".into(),
        })
    }

    async fn open_at(
        params: &ConnectParams,
        host: &str,
        port: u16,
        database: &str,
    ) -> Result<Opened, Error> {
        let address = if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        let failed = |e: io::Error| Error::Connect {
            address: address.clone(),
            message: e.to_string(),
        };
        let mut tcp = TcpStream::connect((host, port)).await.map_err(failed)?;
        let _ = tcp.set_nodelay(true);
        let named = params.tls_host.as_deref().unwrap_or(host);
        // The instance belongs to the address, not to the certificate.
        let named = split_host(named).0.to_owned();
        let login = login(params, host, database);
        let stream: Box<dyn Stream> = if params.tls == TlsMode::Strict {
            let config = tls::config(params.tls, &params.tls_files)?;
            let mut stream = tokio_rustls::TlsConnector::from(config)
                .connect(tls::server_name(&named)?, tcp)
                .await
                .map_err(|e| strict_error(&e, params.tls))?;
            pre_login(&mut stream, EncryptionLevel::NotSupported, &address).await?;
            send(&mut stream, PacketType::Tds7Login, &login)
                .await
                .map_err(failed)?;
            Box::new(stream)
        } else {
            let wanted = if params.tls == TlsMode::Disabled {
                EncryptionLevel::Off
            } else {
                EncryptionLevel::On
            };
            let answer = pre_login(&mut tcp, wanted, &address).await?;
            let only_login = match answer {
                EncryptionLevel::NotSupported if params.tls == TlsMode::Disabled => {
                    // The server knows no encryption at all.
                    send(&mut tcp, PacketType::Tds7Login, &login)
                        .await
                        .map_err(failed)?;
                    return Self::log_in(Box::new(tcp), &address).await;
                }
                EncryptionLevel::NotSupported => {
                    return Err(Error::Tls("the server does not support encryption".into()))
                }
                EncryptionLevel::Off => true,
                // The server wants encryption, whatever was asked for.
                _ => false,
            };
            let config = tls::config(params.tls, &params.tls_files)?;
            let mut stream = tokio_rustls::TlsConnector::from(config)
                .connect(tls::server_name(&named)?, Wrapped::new(tcp))
                .await
                .map_err(|e| tls::handshake_error(&e, params.tls))?;
            stream.get_mut().0.handshake = false;
            send(&mut stream, PacketType::Tds7Login, &login)
                .await
                .map_err(failed)?;
            if only_login {
                // The password went encrypted; the rest goes plain.
                Box::new(stream.into_inner().0.tcp)
            } else {
                Box::new(stream)
            }
        };
        Self::log_in(stream, &address).await
    }

    /// Reads the answer to the login.
    async fn log_in(stream: Box<dyn Stream>, address: &str) -> Result<Opened, Error> {
        let (reader, writer) = tokio::io::split(stream);
        let mut tds = Tds {
            reader,
            sender: Arc::new(Sender {
                writer: tokio::sync::Mutex::new(writer),
                request: Mutex::new(Request::default()),
            }),
            raw: BytesMut::new(),
            data: BytesMut::new(),
            ended: false,
            tail: [0; 1 + Done::SIZE],
            packet_size: 4096,
            transaction: 0,
            database: String::new(),
            broken: false,
        };
        let connect_error = |message: String| Error::Connect {
            address: address.to_owned(),
            message,
        };
        let mut infos = Vec::new();
        let mut acknowledged = false;
        let mut elsewhere = None;
        let mut error: Option<ServerError> = None;
        while let Some(token) = tds
            .token()
            .await
            .map_err(|e| connect_error(e.to_string()))?
        {
            match token {
                0xAA | 0xAB => match tds.note(token).await {
                    Ok(Note::Error(e)) => {
                        error.get_or_insert(e);
                    }
                    Ok(Note::Info(info)) => infos.push(info),
                    Err(e) => return Err(connect_error(e.to_string())),
                },
                0xE3 => {
                    if let Some(to) = tds
                        .environment()
                        .await
                        .map_err(|e| connect_error(e.to_string()))?
                    {
                        elsewhere = Some(to);
                    }
                }
                0xAD => {
                    acknowledged = true;
                    tds.skip_token(token)
                        .await
                        .map_err(|e| connect_error(e.to_string()))?;
                }
                _ => tds
                    .skip_token(token)
                    .await
                    .map_err(|e| connect_error(e.to_string()))?,
            }
        }
        if let Some(error) = error {
            return Err(crate::server_error(&error, false));
        }
        if let Some((host, port)) = elsewhere {
            return Ok(Opened::Elsewhere(host, port));
        }
        if !acknowledged {
            return Err(connect_error("the server did not accept the login".into()));
        }
        Ok(Opened::Ready(Box::new(tds), infos))
    }

    /// Sends a batch of statements. The answer is read with [`Tds::token`]
    /// to its end, then [`Tds::finish`] is called.
    pub(crate) async fn batch(&mut self, sql: &str) -> io::Result<()> {
        self.settle().await?;
        let message = sql_batch(sql, self.transaction);
        let sender = self.sender.clone();
        let mut writer = sender.writer.lock().await;
        self.ended = false;
        *lock(&sender.request) = Request {
            running: true,
            attention: false,
        };
        // Half a request would be of no use, also when this is given up.
        self.broken = true;
        let result = async {
            let all = packets(PacketType::SqlBatch, &message, self.packet_size);
            write(&mut *writer, &all, self.packet_size).await
        }
        .await;
        self.broken = result.is_err();
        result
    }

    /// The answer was read to its end. If a cancel was sent meanwhile, its
    /// acknowledgement is waited for, or it would stop the next request.
    /// True if the request was cancelled.
    pub(crate) async fn finish(&mut self) -> io::Result<bool> {
        let cancelled = {
            let mut request = lock(&self.sender.request);
            if !request.attention {
                request.running = false;
            }
            request.attention
        };
        if cancelled {
            self.drain().await?;
        }
        Ok(cancelled)
    }

    /// Leaves an answer that nobody read to its end: a command that was
    /// given up half way.
    async fn settle(&mut self) -> io::Result<()> {
        if self.broken {
            return Err(io::Error::new(io::ErrorKind::ConnectionAborted, CLOSED));
        }
        if !lock(&self.sender.request).running {
            return Ok(());
        }
        self.sender.cancel().await?;
        self.drain().await
    }

    /// Reads packets until the server acknowledged the cancel.
    async fn drain(&mut self) -> io::Result<()> {
        loop {
            while !self.ended {
                self.data.clear();
                self.read_packet().await?;
            }
            self.data.clear();
            if self.tail[0] == 0xFD && Done::read(&self.tail[1..]).attention {
                break;
            }
            self.ended = false;
        }
        *lock(&self.sender.request) = Request::default();
        Ok(())
    }

    /// Reads the next packet into `data`. Giving up on the way loses
    /// nothing.
    async fn read_packet(&mut self) -> io::Result<()> {
        loop {
            if self.raw.len() >= HEADER {
                let length = usize::from(u16::from_be_bytes([self.raw[2], self.raw[3]]));
                if length < HEADER {
                    self.broken = true;
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "the server sent a broken packet",
                    ));
                }
                if self.raw.len() >= length {
                    let mut packet = self.raw.split_to(length);
                    self.ended = packet[1] & 1 != 0;
                    packet.advance(HEADER);
                    self.keep_tail(&packet);
                    if self.data.is_empty() {
                        self.data = packet;
                    } else {
                        self.data.extend_from_slice(&packet);
                    }
                    return Ok(());
                }
                self.raw.reserve(length - self.raw.len());
            } else {
                self.raw.reserve(self.packet_size);
            }
            match self.reader.read_buf(&mut self.raw).await {
                Ok(0) => {
                    self.broken = true;
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, CLOSED));
                }
                Ok(_) => {}
                Err(error) => {
                    self.broken = true;
                    return Err(error);
                }
            }
        }
    }

    fn keep_tail(&mut self, packet: &[u8]) {
        let size = self.tail.len();
        if packet.len() >= size {
            self.tail.copy_from_slice(&packet[packet.len() - size..]);
        } else {
            self.tail.rotate_left(packet.len());
            self.tail[size - packet.len()..].copy_from_slice(packet);
        }
    }

    /// Makes sure that `n` bytes of the message are there.
    async fn need(&mut self, n: usize) -> io::Result<()> {
        while self.data.len() < n {
            if self.ended {
                self.broken = true;
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the answer of the server ends too early",
                ));
            }
            self.read_packet().await?;
        }
        Ok(())
    }

    pub(crate) async fn u8(&mut self) -> io::Result<u8> {
        self.need(1).await?;
        Ok(self.data.get_u8())
    }

    pub(crate) async fn u16(&mut self) -> io::Result<u16> {
        self.need(2).await?;
        Ok(self.data.get_u16_le())
    }

    pub(crate) async fn u32(&mut self) -> io::Result<u32> {
        self.need(4).await?;
        Ok(self.data.get_u32_le())
    }

    pub(crate) async fn u64(&mut self) -> io::Result<u64> {
        self.need(8).await?;
        Ok(self.data.get_u64_le())
    }

    pub(crate) async fn take(&mut self, n: usize) -> io::Result<Bytes> {
        self.need(n).await?;
        Ok(self.data.split_to(n).freeze())
    }

    pub(crate) async fn skip(&mut self, mut n: usize) -> io::Result<()> {
        while n > 0 {
            self.need(1).await?;
            let part = n.min(self.data.len());
            self.data.advance(part);
            n -= part;
        }
        Ok(())
    }

    /// Text with its length in characters before it: in one byte, or two.
    pub(crate) async fn text(&mut self, long: bool) -> io::Result<String> {
        let length = if long {
            usize::from(self.u16().await?)
        } else {
            usize::from(self.u8().await?)
        };
        Ok(crate::value::utf16(&self.take(length * 2).await?))
    }

    /// The kind of the next token; none at the end of the answer.
    pub(crate) async fn token(&mut self) -> io::Result<Option<u8>> {
        while self.data.is_empty() {
            if self.ended {
                return Ok(None);
            }
            self.read_packet().await?;
        }
        Ok(Some(self.data.get_u8()))
    }

    /// An ERROR or INFO token.
    pub(crate) async fn note(&mut self, token: u8) -> io::Result<Note> {
        let mut frame = self.frame().await?;
        let broken = |e: tds_protocol::ProtocolError| {
            io::Error::new(io::ErrorKind::InvalidData, e.to_string())
        };
        Ok(if token == 0xAA {
            Note::Error(ServerError::decode(&mut frame).map_err(broken)?)
        } else {
            Note::Info(ServerInfo::decode(&mut frame).map_err(broken)?)
        })
    }

    /// A token with its length of two bytes, both as `tds-protocol` reads
    /// them.
    async fn frame(&mut self) -> io::Result<Bytes> {
        self.need(2).await?;
        let length = usize::from(u16::from_le_bytes([self.data[0], self.data[1]]));
        self.take(2 + length).await
    }

    pub(crate) async fn done(&mut self) -> io::Result<Done> {
        Ok(Done::read(&self.take(Done::SIZE).await?))
    }

    /// An ENVCHANGE token: follows the database, the transaction and the
    /// size of packets. Another server to connect to is given back.
    pub(crate) async fn environment(&mut self) -> io::Result<Option<(String, u16)>> {
        let mut frame = self.frame().await?;
        // A change this version does not know changes nothing here.
        let Ok(change) = EnvChange::decode(&mut frame) else {
            return Ok(None);
        };
        match (change.env_type, change.new_value) {
            (EnvChangeType::Database, EnvChangeValue::String(name)) => self.database = name,
            (EnvChangeType::PacketSize, EnvChangeValue::String(size)) => {
                if let Some(size) = size.parse().ok().filter(|s| (512..=32767).contains(s)) {
                    self.packet_size = size;
                }
            }
            (EnvChangeType::BeginTransaction, EnvChangeValue::Binary(id)) => {
                let mut number = [0; 8];
                let n = id.len().min(8);
                number[..n].copy_from_slice(&id[..n]);
                self.transaction = u64::from_le_bytes(number);
            }
            (
                EnvChangeType::CommitTransaction
                | EnvChangeType::RollbackTransaction
                | EnvChangeType::DefectTransaction
                | EnvChangeType::TransactionEnded,
                _,
            ) => self.transaction = 0,
            (EnvChangeType::Routing, EnvChangeValue::Routing { host, port }) => {
                return Ok(Some((host, port)))
            }
            _ => {}
        }
        Ok(None)
    }

    /// Passes over a token nothing is done with.
    pub(crate) async fn skip_token(&mut self, token: u8) -> io::Result<()> {
        match token {
            // RETURNSTATUS
            0x79 => self.skip(4).await,
            // DONE, DONEPROC, DONEINPROC
            0xFD..=0xFF => self.skip(Done::SIZE).await,
            // SESSIONSTATE, FEDAUTHINFO
            0xE4 | 0xEE => {
                let length = self.u32().await? as usize;
                self.skip(length).await
            }
            // FEATUREEXTACK
            0xAE => {
                while self.u8().await? != 0xFF {
                    let length = self.u32().await? as usize;
                    self.skip(length).await?;
                }
                Ok(())
            }
            // TABNAME, COLINFO, ORDER, ERROR, INFO, LOGINACK, ENVCHANGE, SSPI
            0xA4 | 0xA5 | 0xA9 | 0xAA | 0xAB | 0xAD | 0xE3 | 0xED => {
                let length = usize::from(self.u16().await?);
                self.skip(length).await
            }
            other => {
                self.broken = true;
                Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("the server sent an unknown token 0x{other:02X}"),
                ))
            }
        }
    }

    /// Says goodbye.
    pub(crate) async fn close(&mut self) -> io::Result<()> {
        self.sender.writer.lock().await.shutdown().await
    }
}

enum Opened {
    Ready(Box<Tds>, Vec<ServerInfo>),
    Elsewhere(String, u16),
}

/// An old server closes a connection that starts with TLS.
fn strict_error(error: &io::Error, mode: TlsMode) -> Error {
    match error.kind() {
        io::ErrorKind::UnexpectedEof
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::BrokenPipe => Error::Tls(format!(
            "{error}: strict encryption needs SQL Server 2022 or later with a certificate of its own"
        )),
        _ => tls::handshake_error(error, mode),
    }
}

async fn send(
    stream: &mut (impl AsyncWrite + Unpin),
    kind: PacketType,
    message: &[u8],
) -> io::Result<()> {
    write(stream, &packets(kind, message, 4096), 4096).await
}

/// Writes packets of `size` bytes. The server wants each in a TLS record
/// of its own and closes the connection otherwise. A write is a record when
/// nothing of the last one waits to be sent, so each is flushed.
async fn write(
    stream: &mut (impl AsyncWrite + Unpin),
    packets: &[u8],
    size: usize,
) -> io::Result<()> {
    for packet in packets.chunks(size) {
        stream.write_all(packet).await?;
        stream.flush().await?;
    }
    Ok(())
}

/// Agrees on the encryption: the level the server answers with.
async fn pre_login(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    encryption: EncryptionLevel,
    address: &str,
) -> Result<EncryptionLevel, Error> {
    let failed = |message: String| Error::Connect {
        address: address.to_owned(),
        message,
    };
    let message = PreLogin::new().with_encryption(encryption).encode();
    send(stream, PacketType::PreLogin, &message)
        .await
        .map_err(|e| failed(e.to_string()))?;
    let mut answer = BytesMut::new();
    loop {
        let mut header = [0; HEADER];
        stream
            .read_exact(&mut header)
            .await
            .map_err(|e| match e.kind() {
                io::ErrorKind::UnexpectedEof => failed(CLOSED.into()),
                _ => failed(e.to_string()),
            })?;
        let length = usize::from(u16::from_be_bytes([header[2], header[3]]));
        // Anything else than an SQL Server answers with something else.
        if header[0] != 0x04 || length < HEADER {
            return Err(failed("this is not a Microsoft SQL Server".into()));
        }
        let start = answer.len();
        answer.resize(start + length - HEADER, 0);
        stream
            .read_exact(&mut answer[start..])
            .await
            .map_err(|e| failed(e.to_string()))?;
        if header[1] & 1 != 0 {
            break;
        }
    }
    PreLogin::decode(answer.freeze())
        .map(|answer| answer.encryption)
        .map_err(|e| failed(e.to_string()))
}

fn login(params: &ConnectParams, host: &str, database: &str) -> Bytes {
    let version = if params.tls == TlsMode::Strict {
        TdsVersion::V8_0
    } else {
        TdsVersion::V7_4
    };
    let mut login = Login7::new()
        .with_tds_version(version)
        .with_sql_auth(params.user.as_str(), params.password.as_str())
        .with_app_name(sondasql_core::APP_NAME)
        .with_server_name(host)
        .with_database(database)
        .with_packet_size(PACKET_SIZE)
        .with_read_only_intent(params.read_only);
    login.library_name = sondasql_core::APP_NAME.into();
    login.hostname = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_default();
    login.encode()
}

/// The host and the instance of `HOST\INSTANCE`. The default instance has
/// a name too, and listens on the usual port.
pub(crate) fn split_host(host: &str) -> (&str, Option<&str>) {
    match host.trim().split_once('\\') {
        Some((host, instance)) => (
            host.trim(),
            Some(instance.trim())
                .filter(|i| !i.is_empty() && !i.eq_ignore_ascii_case("MSSQLSERVER")),
        ),
        None => (host.trim(), None),
    }
}

/// Asks the SQL Server Browser of `host` for the port of `instance`.
async fn browse(host: &str, instance: &str, address: &str) -> Result<u16, Error> {
    let failed = |message: String| Error::Connect {
        address: address.to_owned(),
        message,
    };
    let no_answer = || {
        failed(format!(
            "the SQL Server Browser of {host} does not tell the port of the instance {instance}: it may be off or UDP port {BROWSER_PORT} closed; give the port instead and leave out the instance"
        ))
    };
    let addresses = tokio::net::lookup_host((host, BROWSER_PORT))
        .await
        .map_err(|e| failed(e.to_string()))?;
    let mut question = vec![0x04];
    question.extend_from_slice(instance.as_bytes());
    question.push(0);
    for address in addresses {
        let local = if address.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        let Ok(socket) = UdpSocket::bind(local).await else {
            continue;
        };
        if socket.connect(address).await.is_err() || socket.send(&question).await.is_err() {
            continue;
        }
        let mut answer = vec![0; 4096];
        if let Ok(Ok(length)) =
            tokio::time::timeout(BROWSER_TIMEOUT, socket.recv(&mut answer)).await
        {
            if let Some(port) = browser_port(&answer[..length]) {
                return Ok(port);
            }
        }
    }
    Err(no_answer())
}

/// The TCP port in an answer of the browser, such as
/// `ServerName;HOST;InstanceName;SQLEXPRESS;…;tcp;49172;;`.
fn browser_port(answer: &[u8]) -> Option<u16> {
    let text = String::from_utf8_lossy(answer.get(3..)?).into_owned();
    let mut parts = text.split(';');
    while let Some(name) = parts.next() {
        let value = parts.next()?;
        if name.eq_ignore_ascii_case("tcp") {
            return value.parse().ok();
        }
    }
    None
}

/// A batch with the header that tells which transaction it runs in.
fn sql_batch(sql: &str, transaction: u64) -> Vec<u8> {
    const HEADERS: u32 = 22;
    let mut out = Vec::with_capacity(HEADERS as usize + sql.len() * 2);
    out.extend(HEADERS.to_le_bytes());
    out.extend((HEADERS - 4).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(transaction.to_le_bytes());
    // One request at a time.
    out.extend(1u32.to_le_bytes());
    for unit in sql.encode_utf16() {
        out.extend(unit.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_and_instances() {
        assert_eq!(split_host("db.example.com"), ("db.example.com", None));
        assert_eq!(split_host(r" srv\SQLEXPRESS "), ("srv", Some("SQLEXPRESS")));
        assert_eq!(split_host(r"srv\mssqlserver"), ("srv", None));
        assert_eq!(split_host(r"srv\"), ("srv", None));
    }

    #[test]
    fn the_browser_tells_the_port() {
        let mut answer = vec![5, 0x60, 0];
        answer.extend_from_slice(
            b"ServerName;SRV;InstanceName;SQLEXPRESS;IsClustered;No;Version;16.0.1000.6;tcp;49172;;",
        );
        assert_eq!(browser_port(&answer), Some(49172));
        // Only named pipes, nonsense, nothing.
        assert_eq!(browser_port(b"\x05\0\0ServerName;SRV;np;pipe;;"), None);
        assert_eq!(browser_port(b"\x05"), None);
        assert_eq!(browser_port(b""), None);
    }

    #[test]
    fn messages_become_packets() {
        let message: Vec<u8> = (0..=255).collect();
        let out = packets(PacketType::SqlBatch, &message, 108);
        // 100 + 100 + 56 bytes.
        assert_eq!(out.len(), 256 + 3 * HEADER);
        assert_eq!(&out[..8], &[1, 0, 0, 108, 0, 0, 1, 0]);
        assert_eq!(&out[108..116], &[1, 0, 0, 108, 0, 0, 2, 0]);
        assert_eq!(&out[216..224], &[1, 1, 0, 64, 0, 0, 3, 0]);
        // A cancel is a packet without contents.
        let attention = packets(PacketType::Attention, &[], 4096);
        assert_eq!(&attention[..], &[6, 1, 0, 8, 0, 0, 1, 0]);
    }

    #[test]
    fn ends_of_statements() {
        let data = [0x11, 0, 0xC1, 0, 5, 0, 0, 0, 0, 0, 0, 0];
        let done = Done::read(&data);
        assert_eq!(done.rows, Some(5));
        assert!(done.more && !done.error && !done.attention);
        let data = [0x22, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0];
        let done = Done::read(&data);
        assert_eq!(done.rows, None);
        assert!(done.error && done.attention && !done.more);
    }
}
