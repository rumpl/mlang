package sdk

type CreateOption func(*struct{})
func WithDisplayName(name string) CreateOption { return nil }
func WithLabel(key, value string) CreateOption { return nil }

type SandboxStatus string
const (
    Starting SandboxStatus = "starting"
    Running SandboxStatus = "running"
    Stopped SandboxStatus = "stopped"
)
