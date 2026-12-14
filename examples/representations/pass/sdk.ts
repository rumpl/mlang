export interface Client { sandboxes: SandboxesClient }
export interface CreateOptions { labels: Record<string,string> }
export declare function listSandboxes(cursor: string | undefined): Promise<Page<Sandbox>>;
export declare function create(labels: Record<string, string>): Promise<Sandbox>;
export declare function beginCreate(): Promise<SandboxOperation<Sandbox>>;
