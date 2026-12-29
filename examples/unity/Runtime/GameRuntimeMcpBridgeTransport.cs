using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Net;
using System.Net.Security;
using System.Net.Sockets;
using System.Security.Authentication;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using System.Threading;

namespace lLCroweTool.GameRuntimeMcpHost
{
    // 브리지가 요청을 받는 두 가지 길(http, https)입니다.
    // 요청 처리 쪽은 Doorway와 Exchange만 보고, 어느 길로 왔는지는 여기서만 갈립니다.
    public sealed partial class GameRuntimeMcpBridge
    {
        // 요청을 받는 창구.
        private abstract class Doorway
        {
            public abstract bool IsListening { get; }

            // 다음 요청이 올 때까지 기다린다. 창구가 닫히면 예외를 던진다.
            public abstract Exchange Accept();

            public abstract void Stop();

            public abstract void Close();
        }

        // 요청 한 건과 그 답을 보내는 길.
        private abstract class Exchange
        {
            // 답을 보내기 시작했는지 여부. 보내지 않고 끝난 연결은 끊는다.
            public bool Replied { get; protected set; }

            // http로 온 요청일 때만 있다. https는 null이다.
            public abstract HttpListenerRequest ListenerRequest { get; }

            // HTTP 요청 모양이 아니어서 읽지 못했는지 여부.
            public abstract bool Malformed { get; }

            public abstract IPAddress RemoteAddress { get; }

            public abstract string Method { get; }

            public abstract string Path { get; }

            public abstract string Header(string name);

            public abstract bool TryReadBody(int maxBytes, out string body);

            public abstract void Write(int statusCode, byte[] body);

            public abstract void Close(bool abort);
        }

        private sealed class PlainDoorway : Doorway
        {
            private readonly HttpListener listener;

            public PlainDoorway(HttpListener listener)
            {
                this.listener = listener;
            }

            public override bool IsListening => listener.IsListening;

            public override Exchange Accept()
            {
                return new PlainExchange(listener.GetContext());
            }

            public override void Stop()
            {
                listener.Stop();
            }

            public override void Close()
            {
                listener.Close();
            }
        }

        private sealed class PlainExchange : Exchange
        {
            private readonly HttpListenerContext context;

            public PlainExchange(HttpListenerContext context)
            {
                this.context = context;
            }

            public override HttpListenerRequest ListenerRequest => context.Request;

            public override bool Malformed => false;

            public override IPAddress RemoteAddress =>
                context.Request.RemoteEndPoint?.Address;

            public override string Method => context.Request.HttpMethod;

            public override string Path => context.Request.Url?.AbsolutePath;

            public override string Header(string name)
            {
                return context.Request.Headers[name];
            }

            public override bool TryReadBody(int maxBytes, out string body)
            {
                HttpListenerRequest request = context.Request;
                body = string.Empty;

                if (request.ContentLength64 > maxBytes)
                {
                    return false;
                }

                using (var memory = new MemoryStream())
                {
                    byte[] buffer = new byte[4096];
                    int totalBytes = 0;

                    while (true)
                    {
                        int readBytes =
                            request.InputStream.Read(
                                buffer,
                                0,
                                buffer.Length);

                        if (readBytes <= 0)
                        {
                            break;
                        }

                        totalBytes += readBytes;
                        if (totalBytes > maxBytes)
                        {
                            return false;
                        }

                        memory.Write(buffer, 0, readBytes);
                    }

                    Encoding encoding =
                        request.ContentEncoding ?? Encoding.UTF8;

                    body = encoding.GetString(memory.ToArray());
                    return true;
                }
            }

            public override void Write(int statusCode, byte[] body)
            {
                Replied = true;

                HttpListenerResponse response = context.Response;
                response.StatusCode = statusCode;
                response.ContentType =
                    "application/json; charset=utf-8";
                response.ContentLength64 = body.Length;
                response.Headers["Cache-Control"] = "no-store";

                using (Stream output = response.OutputStream)
                {
                    output.Write(body, 0, body.Length);
                }
            }

            public override void Close(bool abort)
            {
                try
                {
                    if (abort)
                    {
                        context.Response.Abort();
                    }
                    else
                    {
                        context.Response.Close();
                    }
                }
                catch (Exception)
                {
                }

                try
                {
                    context.Request.InputStream.Close();
                }
                catch (Exception)
                {
                }
            }
        }

        // 플레이마다 새로 만드는 자체 서명 인증서와 그 개인 키.
        // 개인 키는 이 프로세스 메모리에만 있고 파일이나 Windows 인증서 저장소에 넣지 않는다.
        private sealed class SessionIdentity : IDisposable
        {
            private const int KeyBits = 2048;
            private const string SubjectName = "GameRuntimeMcpBridge";

            private static readonly byte[] DerNull = { 0x05, 0x00 };

            // sha256WithRSAEncryption 1.2.840.113549.1.1.11
            private static readonly byte[] SignatureOid =
                { 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0B };

            // rsaEncryption 1.2.840.113549.1.1.1
            private static readonly byte[] KeyOid =
                { 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x01 };

            // commonName 2.5.4.3
            private static readonly byte[] CommonNameOid = { 0x55, 0x04, 0x03 };

            private readonly RSACryptoServiceProvider key;

            private SessionIdentity(
                RSACryptoServiceProvider key,
                X509Certificate2 certificate,
                string fingerprint)
            {
                this.key = key;
                Certificate = certificate;
                Fingerprint = fingerprint;
            }

            public X509Certificate2 Certificate { get; }

            // 인증서 DER의 SHA-256. 16진수 소문자 64자리로, 세션 파일의 tlsCertificateSha256에 적는다.
            public string Fingerprint { get; }

            public static SessionIdentity Create()
            {
                var key = new RSACryptoServiceProvider(KeyBits)
                {
                    PersistKeyInCsp = false
                };

                try
                {
                    byte[] der = BuildCertificate(key);

                    // Unity에서는 X509Certificate2.PrivateKey에 직접 넣을 수 없어 키가 붙은 사본을 만든다.
                    X509Certificate2 certificate;
                    using (var plain = new X509Certificate2(der))
                    {
                        certificate =
                            RSACertificateExtensions.CopyWithPrivateKey(
                                plain,
                                key);
                    }

                    string fingerprint;
                    using (SHA256 sha = SHA256.Create())
                    {
                        fingerprint = ToHex(sha.ComputeHash(der));
                    }

                    return new SessionIdentity(key, certificate, fingerprint);
                }
                catch (Exception)
                {
                    key.Dispose();
                    throw;
                }
            }

            public void Dispose()
            {
                try
                {
                    Certificate.Dispose();
                }
                catch (Exception)
                {
                }

                try
                {
                    key.Dispose();
                }
                catch (Exception)
                {
                }
            }

            // 호스트는 인증서의 지문만 보므로 이름·기간·확장은 모양을 갖추는 데 필요한 만큼만 넣는다.
            private static byte[] BuildCertificate(RSACryptoServiceProvider key)
            {
                RSAParameters publicKey = key.ExportParameters(false);

                byte[] algorithm = Tlv(
                    0x30,
                    Join(Tlv(0x06, SignatureOid), DerNull));

                byte[] name = Tlv(
                    0x30,
                    Tlv(
                        0x31,
                        Tlv(
                            0x30,
                            Join(
                                Tlv(0x06, CommonNameOid),
                                Tlv(
                                    0x0C,
                                    Encoding.ASCII.GetBytes(SubjectName))))));

                DateTime now = DateTime.UtcNow;
                byte[] validity = Tlv(
                    0x30,
                    Join(
                        UtcTime(now.AddDays(-1)),
                        UtcTime(now.AddDays(365))));

                byte[] keyInfo = Tlv(
                    0x30,
                    Join(
                        Tlv(0x30, Join(Tlv(0x06, KeyOid), DerNull)),
                        BitString(
                            Tlv(
                                0x30,
                                Join(
                                    Integer(publicKey.Modulus),
                                    Integer(publicKey.Exponent))))));

                byte[] serial = new byte[16];
                using (RandomNumberGenerator random =
                       RandomNumberGenerator.Create())
                {
                    random.GetBytes(serial);
                }

                // 양수이면서 앞자리가 0이 아니게 한다.
                serial[0] = (byte)((serial[0] & 0x7F) | 0x01);

                byte[] body = Tlv(
                    0x30,
                    Join(
                        Tlv(0xA0, new byte[] { 0x02, 0x01, 0x02 }),
                        Tlv(0x02, serial),
                        algorithm,
                        name,
                        validity,
                        name,
                        keyInfo));

                byte[] signature = key.SignData(
                    body,
                    HashAlgorithmName.SHA256,
                    RSASignaturePadding.Pkcs1);

                return Tlv(
                    0x30,
                    Join(body, algorithm, BitString(signature)));
            }

            private static byte[] Tlv(byte tag, byte[] value)
            {
                var bytes = new List<byte>(value.Length + 6) { tag };

                if (value.Length < 128)
                {
                    bytes.Add((byte)value.Length);
                }
                else
                {
                    var length = new List<byte>(4);
                    for (int rest = value.Length; rest > 0; rest >>= 8)
                    {
                        length.Insert(0, (byte)rest);
                    }

                    bytes.Add((byte)(0x80 | length.Count));
                    bytes.AddRange(length);
                }

                bytes.AddRange(value);
                return bytes.ToArray();
            }

            private static byte[] Join(params byte[][] parts)
            {
                int total = 0;
                for (int index = 0; index < parts.Length; index++)
                {
                    total += parts[index].Length;
                }

                byte[] bytes = new byte[total];
                int offset = 0;
                for (int index = 0; index < parts.Length; index++)
                {
                    Buffer.BlockCopy(
                        parts[index],
                        0,
                        bytes,
                        offset,
                        parts[index].Length);
                    offset += parts[index].Length;
                }

                return bytes;
            }

            // 부호 없는 큰 수(앞자리부터)를 DER INTEGER로 만든다.
            private static byte[] Integer(byte[] magnitude)
            {
                int skip = 0;
                while (skip < magnitude.Length - 1 &&
                       magnitude[skip] == 0)
                {
                    skip++;
                }

                bool pad = (magnitude[skip] & 0x80) != 0;
                byte[] value =
                    new byte[magnitude.Length - skip + (pad ? 1 : 0)];

                Buffer.BlockCopy(
                    magnitude,
                    skip,
                    value,
                    pad ? 1 : 0,
                    magnitude.Length - skip);

                return Tlv(0x02, value);
            }

            private static byte[] BitString(byte[] value)
            {
                byte[] padded = new byte[value.Length + 1];
                Buffer.BlockCopy(value, 0, padded, 1, value.Length);
                return Tlv(0x03, padded);
            }

            private static byte[] UtcTime(DateTime time)
            {
                return Tlv(
                    0x17,
                    Encoding.ASCII.GetBytes(
                        time.ToString(
                            "yyMMddHHmmss",
                            CultureInfo.InvariantCulture) + "Z"));
            }

            private static string ToHex(byte[] bytes)
            {
                var builder = new StringBuilder(bytes.Length * 2);
                for (int index = 0; index < bytes.Length; index++)
                {
                    builder.Append(
                        bytes[index].ToString(
                            "x2",
                            CultureInfo.InvariantCulture));
                }

                return builder.ToString();
            }
        }

        // https로 듣는 창구. TcpListener로 받은 연결에 TLS 1.2를 얹고 HTTP 요청을 직접 읽는다.
        // TLS 악수와 요청 읽기는 작업 스레드에서 끝내고, 다 읽은 요청만 브리지에 넘긴다.
        // 그래서 말없이 붙어 있는 연결이 브리지의 듣는 스레드를 붙잡지 못한다.
        private sealed class SecureDoorway : Doorway
        {
            // 요청 머리(요청 줄과 헤더) 크기 상한.
            private const int HeadLimitBytes = 16 * 1024;

            // 연결 하나가 TLS 악수와 요청 읽기에 쓸 수 있는 시간. 넘기면 끊는다.
            private const int OpenTimeoutMilliseconds = 5000;

            private readonly TcpListener listener;
            private readonly SessionIdentity identity;
            private readonly Func<int> bodyLimit;
            private readonly int writeTimeoutMilliseconds;
            private readonly int pendingLimit;

            private readonly BlockingCollection<SecureExchange> readyQueue =
                new BlockingCollection<SecureExchange>();

            private readonly CancellationTokenSource stopSource =
                new CancellationTokenSource();

            private readonly object gate = new object();

            // 읽는 중인 연결들. gate 안에서만 만진다.
            private readonly HashSet<TcpClient> openingSet =
                new HashSet<TcpClient>();

            private readonly Thread acceptThread;

            // 받았지만 브리지가 아직 가져가지 않은 연결 수. gate 안에서만 바꾼다.
            private int pendingCount;

            private volatile bool listening;

            // 이미 Start한 listener를 받는다.
            public SecureDoorway(
                TcpListener listener,
                SessionIdentity identity,
                Func<int> bodyLimit,
                int writeTimeoutMilliseconds,
                int pendingLimit)
            {
                this.listener = listener;
                this.identity = identity;
                this.bodyLimit = bodyLimit;
                this.writeTimeoutMilliseconds = writeTimeoutMilliseconds;
                this.pendingLimit = pendingLimit;
                listening = true;

                acceptThread = new Thread(AcceptLoop)
                {
                    IsBackground = true,
                    Name = "GameRuntimeMcpTlsAccept"
                };
                acceptThread.Start();
            }

            public override bool IsListening => listening;

            public override Exchange Accept()
            {
                SecureExchange exchange =
                    readyQueue.Take(stopSource.Token);

                lock (gate)
                {
                    pendingCount--;
                }

                return exchange;
            }

            public override void Stop()
            {
                TcpClient[] openingArray;

                lock (gate)
                {
                    listening = false;
                    openingArray = new TcpClient[openingSet.Count];
                    openingSet.CopyTo(openingArray);
                }

                try
                {
                    stopSource.Cancel();
                }
                catch (ObjectDisposedException)
                {
                }

                try
                {
                    listener.Stop();
                }
                catch (Exception)
                {
                }

                for (int index = 0; index < openingArray.Length; index++)
                {
                    CloseQuietly(openingArray[index]);
                }

                while (readyQueue.TryTake(out SecureExchange exchange))
                {
                    exchange.Close(true);
                }
            }

            public override void Close()
            {
                Stop();

                if (acceptThread.IsAlive)
                {
                    acceptThread.Join(500);
                }

                identity.Dispose();
            }

            private void AcceptLoop()
            {
                while (listening)
                {
                    TcpClient client;

                    try
                    {
                        client = listener.AcceptTcpClient();
                    }
                    catch (Exception)
                    {
                        // 멈추는 중이 아니어도 더 받을 수 없으므로 창구를 닫힌 것으로 둔다.
                        listening = false;

                        try
                        {
                            stopSource.Cancel();
                        }
                        catch (ObjectDisposedException)
                        {
                        }

                        return;
                    }

                    bool admitted;
                    lock (gate)
                    {
                        admitted =
                            listening &&
                            pendingCount < pendingLimit;

                        if (admitted)
                        {
                            pendingCount++;
                            openingSet.Add(client);
                        }
                    }

                    // 밀린 연결이 상한을 넘으면 받지 않고 끊는다.
                    if (!admitted)
                    {
                        CloseQuietly(client);
                        continue;
                    }

                    if (!ThreadPool.QueueUserWorkItem(Open, client))
                    {
                        Finish(client, null);
                    }
                }
            }

            private void Open(object state)
            {
                var client = (TcpClient)state;
                SecureExchange exchange = null;

                try
                {
                    using (var deadline =
                           new CancellationTokenSource(OpenTimeoutMilliseconds))
                    using (deadline.Token.Register(() => CloseQuietly(client)))
                    {
                        client.NoDelay = true;
                        client.SendTimeout = writeTimeoutMilliseconds;

                        var stream = new SslStream(client.GetStream(), false);
                        try
                        {
                            stream.AuthenticateAsServer(
                                identity.Certificate,
                                false,
                                SslProtocols.Tls12,
                                false);

                            exchange = SecureExchange.Read(
                                client,
                                stream,
                                HeadLimitBytes,
                                bodyLimit());
                        }
                        catch (Exception)
                        {
                            exchange = null;
                            DisposeQuietly(stream);
                        }

                        // 기한이 지나 이미 끊은 연결은 넘기지 않는다.
                        if (exchange != null &&
                            deadline.IsCancellationRequested)
                        {
                            exchange.Close(true);
                            exchange = null;
                        }
                    }
                }
                catch (Exception)
                {
                    exchange?.Close(true);
                    exchange = null;
                }

                Finish(client, exchange);
            }

            // 읽기를 끝낸 연결을 브리지에 넘기거나, 넘길 수 없으면 끊는다.
            private void Finish(TcpClient client, SecureExchange exchange)
            {
                bool handed = false;

                lock (gate)
                {
                    openingSet.Remove(client);

                    if (exchange != null && listening)
                    {
                        readyQueue.Add(exchange);
                        handed = true;
                    }
                    else
                    {
                        pendingCount--;
                    }
                }

                if (handed)
                {
                    return;
                }

                if (exchange != null)
                {
                    exchange.Close(true);
                }
                else
                {
                    CloseQuietly(client);
                }
            }

            private static void CloseQuietly(TcpClient client)
            {
                try
                {
                    client.Close();
                }
                catch (Exception)
                {
                }
            }

            private static void DisposeQuietly(Stream stream)
            {
                try
                {
                    stream.Dispose();
                }
                catch (Exception)
                {
                }
            }
        }

        // TLS 위로 온 HTTP/1.1 요청 한 건. 머리와 본문을 모두 읽은 뒤에 만들어진다.
        // 연결 하나에 요청 하나만 받고, 답을 보낸 뒤 닫는다.
        private sealed class SecureExchange : Exchange
        {
            private readonly TcpClient client;
            private readonly SslStream stream;
            private readonly IPAddress remoteAddress;

            private readonly Dictionary<string, string> headerMap =
                new Dictionary<string, string>(
                    StringComparer.OrdinalIgnoreCase);

            private string method = string.Empty;
            private string path;
            private bool malformed;
            private bool bodyTooLarge;
            private byte[] bodyBytes = new byte[0];
            private int closed;

            private SecureExchange(TcpClient client, SslStream stream)
            {
                this.client = client;
                this.stream = stream;
                remoteAddress =
                    (client.Client.RemoteEndPoint as IPEndPoint)?.Address;
            }

            public override HttpListenerRequest ListenerRequest => null;

            public override bool Malformed => malformed;

            public override IPAddress RemoteAddress => remoteAddress;

            public override string Method => method;

            public override string Path => path;

            public override string Header(string name)
            {
                return
                    name != null &&
                    headerMap.TryGetValue(name, out string value)
                        ? value
                        : null;
            }

            public override bool TryReadBody(int maxBytes, out string body)
            {
                body = string.Empty;

                if (bodyTooLarge || bodyBytes.Length > maxBytes)
                {
                    return false;
                }

                body = Encoding.UTF8.GetString(bodyBytes);
                return true;
            }

            public override void Write(int statusCode, byte[] body)
            {
                Replied = true;

                byte[] head = Encoding.ASCII.GetBytes(
                    "HTTP/1.1 " +
                    statusCode.ToString(CultureInfo.InvariantCulture) +
                    " " +
                    ReasonPhrase(statusCode) +
                    "\r\nContent-Type: application/json; charset=utf-8" +
                    "\r\nContent-Length: " +
                    body.Length.ToString(CultureInfo.InvariantCulture) +
                    "\r\nCache-Control: no-store" +
                    "\r\nConnection: close\r\n\r\n");

                byte[] bytes = new byte[head.Length + body.Length];
                Buffer.BlockCopy(head, 0, bytes, 0, head.Length);
                Buffer.BlockCopy(body, 0, bytes, head.Length, body.Length);

                stream.Write(bytes, 0, bytes.Length);
                stream.Flush();
            }

            public override void Close(bool abort)
            {
                if (Interlocked.Exchange(ref closed, 1) != 0)
                {
                    return;
                }

                if (abort)
                {
                    // 소켓을 먼저 닫아 TLS 종료 알림을 기다리지 않는다.
                    try
                    {
                        client.Close();
                    }
                    catch (Exception)
                    {
                    }
                }

                try
                {
                    stream.Dispose();
                }
                catch (Exception)
                {
                }

                try
                {
                    client.Close();
                }
                catch (Exception)
                {
                }
            }

            // 요청 머리와 본문을 읽는다. 연결이 먼저 끊기면 예외를 던진다.
            // HTTP 요청 모양이 아니면 Malformed로 표시해 돌려준다(브리지가 400으로 답한다).
            public static SecureExchange Read(
                TcpClient client,
                SslStream stream,
                int headLimit,
                int bodyLimit)
            {
                var exchange = new SecureExchange(client, stream);
                byte[] buffer = new byte[Math.Min(4096, headLimit)];
                int count = 0;
                int headEnd = -1;

                while (headEnd < 0)
                {
                    if (count == buffer.Length)
                    {
                        if (buffer.Length >= headLimit)
                        {
                            exchange.malformed = true;
                            return exchange;
                        }

                        Array.Resize(
                            ref buffer,
                            Math.Min(headLimit, buffer.Length * 2));
                    }

                    int read =
                        stream.Read(buffer, count, buffer.Length - count);

                    if (read <= 0)
                    {
                        throw new IOException(
                            "요청을 다 받기 전에 연결이 닫혔습니다.");
                    }

                    int searchFrom = Math.Max(0, count - 3);
                    count += read;
                    headEnd = FindHeadEnd(buffer, searchFrom, count);
                }

                if (!exchange.ParseHead(buffer, headEnd, out long contentLength))
                {
                    exchange.malformed = true;
                    return exchange;
                }

                if (contentLength > bodyLimit)
                {
                    exchange.bodyTooLarge = true;
                    return exchange;
                }

                byte[] body = new byte[(int)contentLength];
                int have = Math.Min(count - headEnd, body.Length);
                Buffer.BlockCopy(buffer, headEnd, body, 0, have);

                while (have < body.Length)
                {
                    int read = stream.Read(body, have, body.Length - have);
                    if (read <= 0)
                    {
                        throw new IOException(
                            "요청을 다 받기 전에 연결이 닫혔습니다.");
                    }

                    have += read;
                }

                exchange.bodyBytes = body;
                return exchange;
            }

            // 머리가 끝나는 자리(빈 줄 바로 뒤)를 돌려준다. 아직 없으면 -1이다.
            private static int FindHeadEnd(byte[] buffer, int from, int count)
            {
                for (int index = from; index + 3 < count; index++)
                {
                    if (buffer[index] == '\r' &&
                        buffer[index + 1] == '\n' &&
                        buffer[index + 2] == '\r' &&
                        buffer[index + 3] == '\n')
                    {
                        return index + 4;
                    }
                }

                return -1;
            }

            private bool ParseHead(
                byte[] buffer,
                int headEnd,
                out long contentLength)
            {
                contentLength = 0;

                // 헤더 값의 바이트를 그대로 글자로 옮긴다(Latin-1).
                var text = new StringBuilder(headEnd);
                for (int index = 0; index < headEnd - 4; index++)
                {
                    text.Append((char)buffer[index]);
                }

                string[] lines = text.ToString().Split(
                    new[] { "\r\n" },
                    StringSplitOptions.None);

                string[] requestLine = lines[0].Split(' ');
                if (requestLine.Length != 3 ||
                    requestLine[0].Length == 0 ||
                    !requestLine[1].StartsWith(
                        "/",
                        StringComparison.Ordinal) ||
                    !requestLine[2].StartsWith(
                        "HTTP/1.",
                        StringComparison.Ordinal))
                {
                    return false;
                }

                method = requestLine[0];

                int query = requestLine[1].IndexOf('?');
                path = query < 0
                    ? requestLine[1]
                    : requestLine[1].Substring(0, query);

                for (int index = 1; index < lines.Length; index++)
                {
                    string line = lines[index];
                    int colon = line.IndexOf(':');

                    // 이름 없는 줄, 이어 쓴 줄, 이름에 빈칸이 든 줄은 받지 않는다.
                    if (colon <= 0 ||
                        line.IndexOfAny(new[] { ' ', '\t' }, 0, colon) >= 0)
                    {
                        return false;
                    }

                    string name = line.Substring(0, colon);
                    string value = line.Substring(colon + 1).Trim();

                    // 같은 이름이 여러 번 오면 HttpListener처럼 쉼표로 잇는다.
                    headerMap[name] =
                        headerMap.TryGetValue(name, out string earlier)
                            ? earlier + "," + value
                            : value;
                }

                // 본문 길이는 Content-Length로만 받는다.
                if (headerMap.ContainsKey("Transfer-Encoding"))
                {
                    return false;
                }

                if (!headerMap.TryGetValue(
                        "Content-Length",
                        out string lengthText))
                {
                    return true;
                }

                if (lengthText.Length == 0 || lengthText.Length > 10)
                {
                    return false;
                }

                for (int index = 0; index < lengthText.Length; index++)
                {
                    if (lengthText[index] < '0' || lengthText[index] > '9')
                    {
                        return false;
                    }
                }

                contentLength = long.Parse(
                    lengthText,
                    CultureInfo.InvariantCulture);
                return true;
            }

            // HttpListener가 붙이는 문구와 같게 맞춘다.
            private static string ReasonPhrase(int statusCode)
            {
                switch (statusCode)
                {
                    case 200: return "OK";
                    case 400: return "Bad Request";
                    case 401: return "Unauthorized";
                    case 403: return "Forbidden";
                    case 404: return "Not Found";
                    case 413: return "Request Entity Too Large";
                    case 500: return "Internal Server Error";
                    case 503: return "Service Unavailable";
                    case 504: return "Gateway Timeout";
                    default: return "Status";
                }
            }
        }
    }
}
