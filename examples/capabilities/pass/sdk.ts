type Active = 'starting' | 'running';
export type SandboxStatus = Active | 'stopped' | 'deleted';
export interface CreateSandboxOptions {
  displayName?: string;
  labels?: Record<string, string>;
}
