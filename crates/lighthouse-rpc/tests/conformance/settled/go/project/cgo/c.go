// Package cgo is read from the file cgo writes in its place.
package cgo

/*
static int twice(int x) { return 2 * x; }
*/
import "C"

// Twice doubles, é.
func Twice(v int) int { _ = "é"; return int(C.twice(C.int(v))) } // trails é

/* a block
   of two lines */
func Last() int {
	return int(C.twice(C.int(1))) /* inside */
}

// near the end é, a long long long long long long long long long comment

func Second() {}

// the very end
