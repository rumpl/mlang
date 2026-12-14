package sdk

type Client struct { Sandboxes **SandboxesClient }
func ListSandboxes(cursor *string) (Page[Sandbox], error) { panic("stub") }
func Create(labels map[string]string) (*Sandbox, error) { panic("stub") }
func BeginCreate() (*Operation[*Sandbox], error) { panic("stub") }
func WithLabels(labels map[string]string) CreateOption { panic("stub") }
