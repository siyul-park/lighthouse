package x

// ---- banner ----
func cbanner() {}

// far

// two /* blocks */
/* block
   more */
// three
func cmixed() {} // trails mixed

/* lead */ func csame() {}

var ca, cb = 1, 2 // both

func cone() {}; func ctwo() {} // trails two

type CS struct { // after brace
	// doc A
	A int // trails A
	B int /* x */ // y
	// last in the block
}

// doc
//
//lighthouse:disable-next-line design/x -- why
func cdirected() {}

const (
	// C one
	CC = 1
	CD = 2 // d
	// dangling
)

/* a block
   alone */
func cblock() {}
