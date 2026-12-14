from urllib.request import urlopen


class Client:
    def fetch(self, url: str) -> bytes:
        with urlopen(url) as response:
            return response.read()
