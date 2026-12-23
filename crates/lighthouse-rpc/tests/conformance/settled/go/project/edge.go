package x

// ---- banner ----
func banner() {}

// far

// two /* blocks */
/* block */
// three
func mixed() {} // trails mixed

/* lead */ func same() {}

var a, b = 1, 2 // both

func one() {}; func two() {} // trails two

type S struct { // after brace
	// doc A
	A int // trails A
	B int /* x */ // y
	// last in the block
}

// doc
//
//lighthouse:disable-next-line design/x -- why
func directed() {}

const (
	// C one
	C = 1
	D = 2 // d
	// dangling
)

/// three slashes
// two
func slashes() {}

//! bang
func bang() {}

// line
/* block beside */
func beside() {}

const ( // after paren
	E = 1
)
