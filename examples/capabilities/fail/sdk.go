package sdk

type CreateOption func(*struct{})
func WithDisplayName(name string) CreateOption { return nil }
func WithLabel(key string) CreateOption { return nil }

type SandboxStatus string
const Starting SandboxStatus = "starting"
const Running SandboxStatus = "running"
const Stopped SandboxStatus = "finished"
