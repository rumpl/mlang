export interface Client {
  listUsers(): Promise<string[]>;
}
