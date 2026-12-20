package main

import (
	"io"
	"net"
	"os"
	"testing"
	"time"
)

// tcpPair is a connected loopback TCP pair: remote stands for the tailnet
// peer, conn for the tsnet connection splice is handed.
func tcpPair(t *testing.T) (remote, conn *net.TCPConn) {
	t.Helper()
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer l.Close()
	accepted := make(chan net.Conn, 1)
	go func() {
		c, _ := l.Accept()
		accepted <- c
	}()
	r, err := net.Dial("tcp", l.Addr().String())
	if err != nil {
		t.Fatal(err)
	}
	c := <-accepted
	if c == nil {
		t.Fatal("no connection accepted")
	}
	return r.(*net.TCPConn), c.(*net.TCPConn)
}

// A tailnet client that closes its sending side and waits still gets every
// reply: the server reads the end of its input, answers, and closes.
func TestSpliceKeepsRepliesFlowingAfterTheRemoteHalfCloses(t *testing.T) {
	remote, conn := tcpPair(t)
	defer remote.Close()
	fd, err := splice(conn)
	if err != nil {
		t.Fatal(err)
	}
	local := os.NewFile(uintptr(fd), "local")
	defer local.Close()
	deadline := time.Now().Add(5 * time.Second)
	remote.SetDeadline(deadline)
	local.SetDeadline(deadline)

	if _, err := remote.Write([]byte("ping")); err != nil {
		t.Fatal(err)
	}
	if err := remote.CloseWrite(); err != nil {
		t.Fatal(err)
	}
	got, err := io.ReadAll(local)
	if err != nil || string(got) != "ping" {
		t.Fatalf("server read %q, %v; want ping then the end", got, err)
	}
	if _, err := local.Write([]byte("pong")); err != nil {
		t.Fatalf("server could not answer: %v", err)
	}
	local.Close()
	reply, err := io.ReadAll(remote)
	if err != nil || string(reply) != "pong" {
		t.Fatalf("client read %q, %v; want pong then the end", reply, err)
	}
}

// The server closing its side still closes the tailnet connection.
func TestSpliceClosesTheRemoteWhenTheLocalSideCloses(t *testing.T) {
	remote, conn := tcpPair(t)
	defer remote.Close()
	fd, err := splice(conn)
	if err != nil {
		t.Fatal(err)
	}
	local := os.NewFile(uintptr(fd), "local")
	local.Close()
	remote.SetDeadline(time.Now().Add(5 * time.Second))
	if got, err := io.ReadAll(remote); err != nil || len(got) != 0 {
		t.Fatalf("client read %q, %v; want the end", got, err)
	}
}
