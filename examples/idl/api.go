package catalog

import "context"

type Book struct{ Title string }

type Catalog interface {
	Get(ctx context.Context, id string) (*Book, error)
}
