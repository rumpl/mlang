export interface RequestOptions { signal?: AbortSignal }
export interface Book { title: string }
export interface Catalog { get(id: string, options?: RequestOptions): Promise<Book> }
