from enum import Enum

class SandboxStatus(Enum):
    STARTING = 'starting'
    RUNNING = 'running'
    STOPPED = 'finished'

class SandboxesClient:
    def create(self, *, display_name: int = 0, labels: dict[str, str] = {}) -> None: ...
