export type SandboxStatus = 'starting' | 'running' | 'finished';
export interface CreateSandboxOptions {
  displayName: string;
  labels?: Record<string, string>;
}
