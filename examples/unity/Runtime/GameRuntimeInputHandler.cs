using System;
using UnityEngine;
using Result = lLCroweTool.GameRuntimeMcpHost.GameRuntimeMcpBridge.RuntimeCommandResult;

namespace lLCroweTool.GameRuntimeMcpHost
{
    /// <summary>
    /// 개발용 브리지의 선택적 가상 입력 명령 등록기
    /// 브리지와 같은 게임 오브젝트에 배치
    /// </summary>
    [DisallowMultipleComponent]
    [RequireComponent(typeof(GameRuntimeMcpBridge))]
    public sealed class GameRuntimeInputHandler : MonoBehaviour
    {
#if UNITY_EDITOR || DEVELOPMENT_BUILD
        private const string DriverType =
            "lLCroweTool.RuntimeInput.GameInputDriver, lLCroweTool.MCPToolSuite.RuntimeInput";
        private const string ResetCommand = "runtime.input.reset";

        [Serializable]
        private sealed class Reply
        {
            public bool ok = false;
            public string error = string.Empty;
        }

        private GameRuntimeMcpBridge bridge;
        private Func<string, string, string> execute;
        private bool ownsInput;

        private void OnEnable()
        {
            bridge = GetComponent<GameRuntimeMcpBridge>();
            if (bridge != GameRuntimeMcpBridge.Instance)
            {
                bridge = null;
                return;
            }

            if (!bridge.RegisterAll(this, out string error,
                    Bind("runtime.input.status"),
                    Bind("runtime.input.mouse"),
                    Bind("runtime.input.key"),
                    Bind("runtime.input.text"),
                    Bind(ResetCommand)))
            {
                bridge = null;
                Debug.LogWarning($"[GameRuntimeInputHandler] {error}", this);
                return;
            }

            bridge.SessionStopped += ReleaseInput;
        }

        private void OnDisable()
        {
            if (bridge != null)
            {
                bridge.SessionStopped -= ReleaseInput;
                bridge.UnregisterAll(this);
                bridge = null;
            }

            ReleaseInput();
        }

        private GameRuntimeMcpBridge.CommandBinding Bind(string command)
        {
            return GameRuntimeMcpBridge.Bind(command, request => Dispatch(command, request));
        }

        private Result Dispatch(string command, string request)
        {
            // 선택 모듈이 없는 프로젝트와의 호환을 위한 지연 연결
            if (execute == null)
            {
                Type driver = Type.GetType(DriverType, false);
                if (driver != null)
                {
                    execute = (Func<string, string, string>)Delegate.CreateDelegate(
                        typeof(Func<string, string, string>), driver, "Execute", false, false);
                }

                if (execute == null)
                {
                    return Result.Fail("input_unavailable", "MCPToolSuite RuntimeInput 모듈을 확인하세요.");
                }
            }

            string json = execute(command, request);
            Reply reply = JsonUtility.FromJson<Reply>(json);
            if (reply == null || !reply.ok)
            {
                return Result.Fail("input_rejected", reply?.error ?? "가상 입력 요청이 거절되었습니다.");
            }

            if (command != "runtime.input.status")
            {
                ownsInput = command != ResetCommand;
            }

            // 드라이버가 반환한 JSON 객체의 중복 인코딩 방지
            Result result = Result.Ok();
            result.DataJson = json;
            return result;
        }

        private void ReleaseInput()
        {
            if (!ownsInput)
            {
                return;
            }

            ownsInput = false;
            execute(ResetCommand, "{}");
        }
#endif
    }
}
