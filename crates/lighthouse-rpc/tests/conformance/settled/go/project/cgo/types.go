package cgo

/*
typedef struct { int x; } point;
*/
import "C"

type Point C.point

var Size C.size_t

var Zero = C.sizeof_int

type Held struct {
	At   C.point
	Size C.size_t
}

func held(p C.point) C.int { return p.x } // é
