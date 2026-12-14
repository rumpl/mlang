from typing import Literal

SandboxStatus = Literal['starting', 'running', 'stopped']

class SandboxesClient:
    def create(self, *, display_name: str = '', labels: dict[str, str] = {}) -> None: ...
