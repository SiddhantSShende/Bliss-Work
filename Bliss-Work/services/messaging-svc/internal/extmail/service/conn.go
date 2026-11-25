package service

import (
	"github.com/task-board/messaging-svc/internal/extmail/imapc"
	"github.com/task-board/messaging-svc/internal/store"
)

type connected struct {
	c *imapc.Client
	w *store.ExtAccountWork
}

func (c *connected) close() { _ = c.c.Close() }
