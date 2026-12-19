package calls

import (
	"errors"
	"fmt"
	"strings"
	"sync"
	"testing"
)

// Guard embeds a type of the standard library, whose methods it promotes.
type Guard struct{ sync.Mutex }

func local() {}

// label is a named constant: Go states it as a constant argument.
const label = "case"

// Run calls what the project declares, what it does not, and a function value.
func Run(g *Guard, b *strings.Builder, t *testing.T, f func()) {
	g.Lock()
	b.WriteString(fmt.Sprint(len("x")))
	t.Run("a", func(t *testing.T) { local() })
	t.Run(label, nil)
	f()
	_ = errors.New("x")
	panic("p")
}
