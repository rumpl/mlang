class Book:
    title: str

class Catalog:
    async def get(self, id: str) -> Book: ...
