using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Net;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Reflection;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using MelonLoader;

namespace DcgoRecorder
{
    /// <summary>
    /// Non-blocking background uploader for completed DCGO raw JSONL games.
    ///
    /// On every completed game (TurnStateMachine.EndGame + Snapshot.EndGame), the game's
    /// lines are gzip-compressed and written atomically to UserData/DcgoRecorder/outbox/.
    /// A single background thread drains outbox/ via HTTPS POST to the configured ingestion
    /// endpoint (default: https://inbetweentheatre.duckdns.org/dcgo/recordings/upload) and
    /// moves accepted files to uploaded/. Failed network attempts remain in outbox/ and
    /// retry automatically on the next completed game or next DCGO launch.
    ///
    /// Runtime config (optional) in UserData/DcgoRecorder/upload.json:
    ///   { "enabled": true, "url": "https://...", "token": "...", "uploader": "alice" }
    /// Build-time defaults can also be baked via MSBuild properties -p:UploadUrl / -p:UploadToken.
    /// </summary>
    internal static class Uploader
    {
        static string _baseDir;
        static string _outboxDir;
        static string _uploadedDir;
        static string _rejectedDir;
        static MelonLogger.Instance _log;

        static bool _enabled = true;
        static string _url = "";
        static string _token = "";
        static string _uploaderId = "";

        static readonly AutoResetEvent Wake = new AutoResetEvent(false);
        static readonly object InitGate = new object();
        static bool _started;
        static HttpClient _http;

        public static void Initialize(string baseDir, MelonLogger.Instance logger)
        {
            lock (InitGate)
            {
                if (_started) return;
                _baseDir = baseDir;
                _outboxDir = Path.Combine(baseDir, "outbox");
                _uploadedDir = Path.Combine(baseDir, "uploaded");
                _rejectedDir = Path.Combine(baseDir, "rejected");
                _log = logger;

                Directory.CreateDirectory(_outboxDir);
                Directory.CreateDirectory(_uploadedDir);
                Directory.CreateDirectory(_rejectedDir);

                LoadConfig();

                if (!_enabled)
                {
                    _log?.Msg("upload: disabled via upload.json (local recording only)");
                    _started = true;
                    return;
                }
                if (string.IsNullOrWhiteSpace(_url))
                {
                    _log?.Msg("upload: no upload URL configured (local recording only)");
                    _started = true;
                    return;
                }

                try
                {
                    ServicePointManager.SecurityProtocol |= SecurityProtocolType.Tls12;
                }
                catch { }

                _http = new HttpClient { Timeout = TimeSpan.FromSeconds(25) };
                _http.DefaultRequestHeaders.UserAgent.ParseAdd("DcgoRecorder/" + Core.RecorderVersion);

                var worker = new Thread(DrainLoop)
                {
                    Name = "DcgoRecorder-Uploader",
                    IsBackground = true,
                };
                worker.Start();
                _started = true;

                var pending = Directory.GetFiles(_outboxDir, "*.jsonl.gz").Length;
                _log?.Msg($"upload: enabled -> {_url} (uploader='{_uploaderId}', pending={pending})");
                if (pending > 0) Wake.Set();
            }
        }

        public static void EnqueueCompletedGame(List<string> lines)
        {
            if (!_enabled || string.IsNullOrWhiteSpace(_url))
                return;
            if (lines == null || lines.Count < 5 || string.IsNullOrEmpty(_outboxDir))
                return;

            try
            {
                var stamp = DateTime.UtcNow.ToString("yyyyMMddTHHmmssZ");
                var shortId = Guid.NewGuid().ToString("N").Substring(0, 8);
                var fileName = $"game-{stamp}-{shortId}.jsonl.gz";
                var tmpPath = Path.Combine(_outboxDir, fileName + ".tmp");
                var finalPath = Path.Combine(_outboxDir, fileName);

                using (var fs = new FileStream(tmpPath, FileMode.Create, FileAccess.Write, FileShare.None))
                using (var gz = new GZipStream(fs, CompressionLevel.Optimal))
                using (var sw = new StreamWriter(gz, new UTF8Encoding(false)))
                {
                    for (int i = 0; i < lines.Count; i++)
                    {
                        sw.Write(lines[i]);
                        sw.Write('\n');
                    }
                }

                if (File.Exists(finalPath)) File.Delete(finalPath);
                File.Move(tmpPath, finalPath);

                if (_enabled && !string.IsNullOrWhiteSpace(_url))
                    Wake.Set();
            }
            catch (Exception e)
            {
                _log?.Warning("upload: failed to stage completed game: " + e.Message);
            }
        }

        static void DrainLoop()
        {
            // Small initial delay so game boot isn't competing for network/CPU
            Thread.Sleep(3000);
            while (true)
            {
                try
                {
                    DrainOutboxOnce();
                }
                catch (Exception e)
                {
                    _log?.Warning("upload: drain error: " + e.Message);
                }

                // Wait for next completed game, or retry offline queue every 5 minutes
                Wake.WaitOne(TimeSpan.FromMinutes(5));
            }
        }

        static void DrainOutboxOnce()
        {
            if (!_enabled || string.IsNullOrWhiteSpace(_url) || _http == null) return;
            if (!Directory.Exists(_outboxDir)) return;

            var files = Directory.GetFiles(_outboxDir, "*.jsonl.gz")
                .OrderBy(f => f, StringComparer.Ordinal)
                .ToArray();

            foreach (var path in files)
            {
                var name = Path.GetFileName(path);
                try
                {
                    var payload = File.ReadAllBytes(path);
                    if (payload.Length == 0)
                    {
                        MoveSafe(path, Path.Combine(_rejectedDir, name));
                        continue;
                    }

                    using (var req = new HttpRequestMessage(HttpMethod.Post, _url))
                    {
                        var content = new ByteArrayContent(payload);
                        content.Headers.ContentType = new MediaTypeHeaderValue("application/x-ndjson");
                        content.Headers.ContentEncoding.Add("gzip");
                        req.Content = content;

                        if (!string.IsNullOrEmpty(_token))
                            req.Headers.TryAddWithoutValidation("X-Upload-Token", _token);
                        req.Headers.TryAddWithoutValidation("X-Recorder-Version", Core.RecorderVersion);
                        if (!string.IsNullOrEmpty(_uploaderId))
                            req.Headers.TryAddWithoutValidation("X-Uploader-Id", _uploaderId);
                        req.Headers.TryAddWithoutValidation("X-File-Name", name);

                        var resp = _http.SendAsync(req).GetAwaiter().GetResult();
                        int code = (int)resp.StatusCode;
                        if (code >= 200 && code < 300)
                        {
                            MoveSafe(path, Path.Combine(_uploadedDir, name));
                            _log?.Msg($"upload: sent {name} ({payload.Length} B gz) -> HTTP {code}");
                        }
                        else if (code == 401 || code == 403)
                        {
                            _enabled = false;
                            _log?.Error($"upload: authentication failed (HTTP {code}) for {name}; check upload.json token and restart. Pausing upload queue.");
                            break;
                        }
                        else if (code == 400 || code == 413 || code == 422)
                        {
                            MoveSafe(path, Path.Combine(_rejectedDir, name));
                            _log?.Warning($"upload: server rejected {name} (HTTP {code}); moved to rejected/");
                        }
                        else
                        {
                            _log?.Warning($"upload: transient failure for {name} (HTTP {code}); will retry later");
                            break; // back off until next wake/interval
                        }
                    }
                }
                catch (Exception e)
                {
                    _log?.Warning($"upload: network error for {name} ({e.Message}); will retry later");
                    break;
                }
            }
        }

        static void MoveSafe(string src, string dst)
        {
            try
            {
                if (File.Exists(dst)) File.Delete(dst);
                File.Move(src, dst);
            }
            catch
            {
                try { File.Delete(src); } catch { }
            }
        }

        static void LoadConfig()
        {
            _enabled = true;
            _url = ReadAssemblyMeta("DcgoUploadUrl") ?? "";
            _token = ReadAssemblyMeta("DcgoUploadToken") ?? "";
            _uploaderId = ReadAssemblyMeta("DcgoDefaultUploader") ?? "";

            // Runtime override via UserData/DcgoRecorder/upload.json
            var cfgPath = Path.Combine(_baseDir, "upload.json");
            if (File.Exists(cfgPath))
            {
                try
                {
                    var text = File.ReadAllText(cfgPath, Encoding.UTF8);
                    var enabledVal = ReadJsonBool(text, "enabled");
                    if (enabledVal.HasValue) _enabled = enabledVal.Value;

                    var urlVal = ReadJsonString(text, "url");
                    if (urlVal != null) _url = urlVal.Trim();

                    var tokenVal = ReadJsonString(text, "token");
                    if (tokenVal != null) _token = tokenVal.Trim();

                    var uploaderVal = ReadJsonString(text, "uploader");
                    if (uploaderVal != null) _uploaderId = SanitizeUploader(uploaderVal);
                }
                catch (Exception e)
                {
                    _log?.Warning("upload: failed to parse upload.json: " + e.Message);
                }
            }

            if (string.IsNullOrWhiteSpace(_uploaderId))
                _uploaderId = LoadOrCreateAnonId();
        }

        static string LoadOrCreateAnonId()
        {
            // Stable anonymous per-install ID (no Windows username or PII sent)
            try
            {
                var idPath = Path.Combine(_baseDir, "uploader-id.txt");
                if (File.Exists(idPath))
                {
                    var existing = SanitizeUploader(File.ReadAllText(idPath));
                    if (!string.IsNullOrEmpty(existing)) return existing;
                }
                var created = "anon-" + Guid.NewGuid().ToString("N").Substring(0, 10);
                File.WriteAllText(idPath, created + Environment.NewLine, new UTF8Encoding(false));
                return created;
            }
            catch
            {
                return "anon";
            }
        }

        static string SanitizeUploader(string raw)
        {
            if (string.IsNullOrWhiteSpace(raw)) return "";
            var sb = new StringBuilder();
            foreach (var ch in raw.Trim())
            {
                if ((ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') ||
                    (ch >= '0' && ch <= '9') || ch == '-' || ch == '_')
                    sb.Append(ch);
                if (sb.Length >= 32) break;
            }
            return sb.ToString();
        }

        static string ReadAssemblyMeta(string key)
        {
            try
            {
                var attrs = typeof(Core).Assembly.GetCustomAttributes<AssemblyMetadataAttribute>();
                foreach (var a in attrs)
                    if (string.Equals(a.Key, key, StringComparison.Ordinal))
                        return a.Value;
            }
            catch { }
            return null;
        }

        static string ReadJsonString(string json, string key)
        {
            var m = Regex.Match(
                json,
                "\"" + Regex.Escape(key) + "\"\\s*:\\s*\"((?:\\\\.|[^\"\\\\])*)\"",
                RegexOptions.CultureInvariant);
            if (!m.Success) return null;
            return Regex.Unescape(m.Groups[1].Value);
        }

        static bool? ReadJsonBool(string json, string key)
        {
            var m = Regex.Match(
                json,
                "\"" + Regex.Escape(key) + "\"\\s*:\\s*(true|false)",
                RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);
            if (!m.Success) return null;
            return string.Equals(m.Groups[1].Value, "true", StringComparison.OrdinalIgnoreCase);
        }
    }
}
