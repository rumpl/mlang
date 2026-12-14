pub struct Book { pub title: String }
pub struct Catalog;
impl Catalog {
    pub async fn get(&self, id: &str) -> Result<Book> { todo!() }
}
