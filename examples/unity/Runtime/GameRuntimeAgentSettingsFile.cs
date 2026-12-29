using System;
using System.Collections.Generic;
using System.IO;
using System.Text;

namespace lLCroweTool.GameRuntimeMcpHost
{
    /// <summary>
    /// agent 설정 파일(JSON)에서 화면에 보일 것만 읽는 도우미
    /// 적혀 있는 AI 프로그램 이름과 그 모델, 기본 AI 프로그램만 읽고 나머지 칸은 건너뜀
    /// </summary>
    public static class GameRuntimeAgentSettingsFile
    {
        private const int MaxDepth = 64;
        private const long MaxFileBytes = 4L * 1024L * 1024L;

        /// <summary>
        /// 설정 파일에 적힌 AI 프로그램 하나입니다.
        /// </summary>
        public readonly struct ProviderEntry
        {
            /// <summary>
            /// 설정 파일의 providers 아래에 적힌 이름입니다.
            /// </summary>
            public readonly string Name;

            /// <summary>
            /// 그 AI 프로그램의 model 칸입니다. 적지 않았으면 빈 문자열입니다.
            /// </summary>
            public readonly string Model;

            internal ProviderEntry(string name, string model)
            {
                Name = name ?? string.Empty;
                Model = model ?? string.Empty;
            }
        }

        /// <summary>
        /// 설정 파일에서 읽은 요약입니다.
        /// </summary>
        public sealed class Summary
        {
            private readonly List<ProviderEntry> providerList = new List<ProviderEntry>();

            /// <summary>
            /// 종류가 AI 프로그램을 적지 않았을 때 쓰는 이름입니다. 파일에 적지 않았고 AI 프로그램이 하나뿐이면 그 이름입니다. 알 수 없으면 빈 문자열입니다.
            /// </summary>
            public string DefaultProvider { get; internal set; } = string.Empty;

            /// <summary>
            /// 설정 파일에 적힌 AI 프로그램들입니다. 적힌 순서 그대로입니다.
            /// </summary>
            public IReadOnlyList<ProviderEntry> Providers => providerList;

            /// <summary>
            /// 그 이름의 AI 프로그램이 설정 파일에 적혀 있는지 봅니다.
            /// </summary>
            public bool Has(string name)
            {
                return IndexOf(name) >= 0;
            }

            /// <summary>
            /// 그 이름의 AI 프로그램에 적힌 모델입니다. 없으면 빈 문자열입니다.
            /// </summary>
            public string ModelOf(string name)
            {
                int index = IndexOf(name);
                return index < 0 ? string.Empty : providerList[index].Model;
            }

            internal void Add(string name, string model)
            {
                if (IndexOf(name) < 0)
                {
                    providerList.Add(new ProviderEntry(name, model));
                }
            }

            private int IndexOf(string name)
            {
                for (int index = 0; index < providerList.Count; index++)
                {
                    if (string.Equals(providerList[index].Name, name, StringComparison.Ordinal))
                    {
                        return index;
                    }
                }

                return -1;
            }
        }

        /// <summary>
        /// 설정 파일을 읽어 요약을 만듭니다. 파일이 없거나 JSON 객체가 아니면 false입니다.
        /// </summary>
        public static bool TryRead(string path, out Summary summary, out string error)
        {
            summary = null;
            error = string.Empty;

            if (string.IsNullOrEmpty(path) || !File.Exists(path))
            {
                error = "설정 파일이 없습니다.";
                return false;
            }

            string text;
            try
            {
                if (new FileInfo(path).Length > MaxFileBytes)
                {
                    error = "설정 파일이 너무 큽니다.";
                    return false;
                }

                text = File.ReadAllText(path, Encoding.UTF8);
            }
            catch (Exception exception) when (exception is IOException || exception is UnauthorizedAccessException)
            {
                error = $"설정 파일을 읽지 못했습니다. {exception.GetType().Name}";
                return false;
            }

            return TryParse(text, out summary, out error);
        }

        /// <summary>
        /// 설정 파일의 내용(JSON 글)에서 요약을 만듭니다. JSON 객체가 아니면 false입니다.
        /// </summary>
        public static bool TryParse(string json, out Summary summary, out string error)
        {
            summary = null;
            error = string.Empty;

            if (string.IsNullOrEmpty(json))
            {
                error = "설정 파일이 비어 있습니다.";
                return false;
            }

            var reader = new Reader(json);
            var result = new Summary();
            string defaultProvider = null;

            if (!reader.Open('{'))
            {
                error = "설정 파일이 JSON 객체가 아닙니다.";
                return false;
            }

            bool first = true;
            while (true)
            {
                if (!reader.NextKey(ref first, '}', out string key, out bool ended))
                {
                    error = "설정 파일의 JSON을 읽지 못했습니다.";
                    return false;
                }

                if (ended)
                {
                    break;
                }

                bool read;
                if (key == "providers" && reader.Peek() == '{')
                {
                    read = ReadProviders(ref reader, result);
                }
                else if (key == "defaultProvider" && reader.Peek() == '"')
                {
                    read = reader.ReadText(out defaultProvider);
                }
                else
                {
                    read = reader.SkipValue(0);
                }

                if (!read)
                {
                    error = "설정 파일의 JSON을 읽지 못했습니다.";
                    return false;
                }
            }

            if (!string.IsNullOrEmpty(defaultProvider))
            {
                result.DefaultProvider = defaultProvider;
            }
            else if (result.Providers.Count == 1)
            {
                result.DefaultProvider = result.Providers[0].Name;
            }

            summary = result;
            return true;
        }

        private static bool ReadProviders(ref Reader reader, Summary result)
        {
            if (!reader.Open('{'))
            {
                return false;
            }

            bool first = true;
            while (true)
            {
                if (!reader.NextKey(ref first, '}', out string name, out bool ended))
                {
                    return false;
                }

                if (ended)
                {
                    return true;
                }

                if (reader.Peek() != '{')
                {
                    if (!reader.SkipValue(0))
                    {
                        return false;
                    }

                    continue;
                }

                if (!ReadProvider(ref reader, out string model))
                {
                    return false;
                }

                result.Add(name, model);
            }
        }

        private static bool ReadProvider(ref Reader reader, out string model)
        {
            model = string.Empty;
            if (!reader.Open('{'))
            {
                return false;
            }

            bool first = true;
            while (true)
            {
                if (!reader.NextKey(ref first, '}', out string key, out bool ended))
                {
                    return false;
                }

                if (ended)
                {
                    return true;
                }

                bool read = key == "model" && reader.Peek() == '"'
                    ? reader.ReadText(out model)
                    : reader.SkipValue(1);
                if (!read)
                {
                    return false;
                }
            }
        }

        // 필요한 칸만 꺼내고 나머지는 모양만 보고 건너뛰는 작은 JSON 읽기
        private struct Reader
        {
            private readonly string text;
            private int index;

            public Reader(string text)
            {
                this.text = text;
                // 파일 맨 앞의 BOM은 건너뜀
                index = text.Length > 0 && text[0] == '\uFEFF' ? 1 : 0;
            }

            public char Peek()
            {
                SkipSpace();
                return index < text.Length ? text[index] : '\0';
            }

            public bool Open(char bracket)
            {
                if (Peek() != bracket)
                {
                    return false;
                }

                index++;
                return true;
            }

            // 객체의 다음 이름을 읽고 값 앞에서 멈춤. 객체가 끝났으면 ended가 true
            public bool NextKey(ref bool first, char close, out string key, out bool ended)
            {
                key = string.Empty;
                ended = false;
                char next = Peek();

                if (next == close)
                {
                    index++;
                    ended = true;
                    return true;
                }

                if (!first)
                {
                    if (next != ',')
                    {
                        return false;
                    }

                    index++;
                }

                first = false;
                if (Peek() != '"' || !ReadText(out key))
                {
                    return false;
                }

                if (Peek() != ':')
                {
                    return false;
                }

                index++;
                return true;
            }

            public bool ReadText(out string value)
            {
                value = string.Empty;
                if (Peek() != '"')
                {
                    return false;
                }

                index++;
                var builder = new StringBuilder();
                while (index < text.Length)
                {
                    char character = text[index++];
                    if (character == '"')
                    {
                        value = builder.ToString();
                        return true;
                    }

                    if (character != '\\')
                    {
                        builder.Append(character);
                        continue;
                    }

                    if (index >= text.Length)
                    {
                        return false;
                    }

                    char escaped = text[index++];
                    switch (escaped)
                    {
                        case '"': builder.Append('"'); break;
                        case '\\': builder.Append('\\'); break;
                        case '/': builder.Append('/'); break;
                        case 'b': builder.Append('\b'); break;
                        case 'f': builder.Append('\f'); break;
                        case 'n': builder.Append('\n'); break;
                        case 'r': builder.Append('\r'); break;
                        case 't': builder.Append('\t'); break;
                        case 'u':
                            if (index + 4 > text.Length ||
                                !ushort.TryParse(
                                    text.Substring(index, 4),
                                    System.Globalization.NumberStyles.HexNumber,
                                    System.Globalization.CultureInfo.InvariantCulture,
                                    out ushort code))
                            {
                                return false;
                            }

                            builder.Append((char)code);
                            index += 4;
                            break;
                        default:
                            return false;
                    }
                }

                return false;
            }

            public bool SkipValue(int depth)
            {
                if (depth > MaxDepth)
                {
                    return false;
                }

                char next = Peek();
                if (next == '"')
                {
                    return ReadText(out _);
                }

                if (next == '{')
                {
                    index++;
                    bool first = true;
                    while (true)
                    {
                        if (!NextKey(ref first, '}', out _, out bool ended))
                        {
                            return false;
                        }

                        if (ended)
                        {
                            return true;
                        }

                        if (!SkipValue(depth + 1))
                        {
                            return false;
                        }
                    }
                }

                if (next == '[')
                {
                    index++;
                    bool first = true;
                    while (true)
                    {
                        char item = Peek();
                        if (item == ']')
                        {
                            index++;
                            return true;
                        }

                        if (!first)
                        {
                            if (item != ',')
                            {
                                return false;
                            }

                            index++;
                        }

                        first = false;
                        if (!SkipValue(depth + 1))
                        {
                            return false;
                        }
                    }
                }

                // 수, true, false, null은 다음 구분 글자까지 건너뜀
                int start = index;
                while (index < text.Length)
                {
                    char character = text[index];
                    if (character == ',' || character == '}' || character == ']' || char.IsWhiteSpace(character))
                    {
                        break;
                    }

                    index++;
                }

                return index > start;
            }

            private void SkipSpace()
            {
                while (index < text.Length && char.IsWhiteSpace(text[index]))
                {
                    index++;
                }
            }
        }
    }
}
