export interface Client { sandboxes: SandboxesClient }
export interface CreateOptions { labels: Record<string,number> }
export declare function listSandboxes(cursor: string | undefined): Page<Sandbox>;
export declare function create(labels: Record<string, string>): Promise<Sandbox>;
export declare function beginCreate(): Promise<SandboxOperation<Sandbox>>;
