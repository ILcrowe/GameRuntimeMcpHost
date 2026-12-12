"""배포 모듈 목록이 src/ 의 실제 모듈과 어긋나지 않는지 확인한다.

repo 소스 경로에서는 src/ 를 sys.path 에 직접 넣어 동작하므로, pyproject 의
py-modules 누락은 설치 패키지에서만 import 실패로 드러난다. 이 테스트가 그
누락을 저장소 안에서 먼저 잡는다.
"""

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).parents[1]


def declared_py_modules():
    text = (ROOT / "pyproject.toml").read_text(encoding="utf-8")
    match = re.search(r"^py-modules\s*=\s*\[(.*?)\]", text, re.MULTILINE | re.DOTALL)
    if match is None:
        raise AssertionError("pyproject.toml 에 [tool.setuptools].py-modules 가 없습니다.")
    return set(re.findall(r'"([^"]+)"', match.group(1)))


class PackagingContractTests(unittest.TestCase):
    def test_every_src_module_is_distributed(self):
        source_modules = {path.stem for path in (ROOT / "src").glob("*.py")}
        self.assertEqual(declared_py_modules(), source_modules)


if __name__ == "__main__":
    unittest.main()
