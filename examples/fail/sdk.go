package sdk

type Client struct{}
type Stream struct{}

func (s *Stream) Read(p string) (int, error) { return 0, nil }
