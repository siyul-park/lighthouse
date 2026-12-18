package sdk

import (
	"fmt"
	"net/url"
	"path/filepath"
)

//go:generate go run ./gen

// ProtocolVersion is the wire protocol version this package implements.
const ProtocolVersion = "0.14"

// SemanticReferences names the capability of reporting type-resolved references.
const SemanticReferences = "semantic-references"

// Calls names the capability of stating every call written with a name, whoever
// declares what it calls.
const Calls = "calls"

// Extent names the capability of reporting the full range of declarations.
const Extent = "extent"

// Overlays names the capability of analyzing overlay text instead of the disk.
const Overlays = "overlays"

// Path is the directory the folder names; it fails for a URI that is not a
// file URI of this machine.
func (f WorkspaceFolder) Path() (string, error) {
	u, err := url.Parse(f.URI)
	if err != nil {
		return "", err
	}
	if u.Scheme != "file" || (u.Host != "" && u.Host != "localhost") {
		return "", fmt.Errorf("%q is not a file URI", f.URI)
	}
	return filepath.Clean(filepath.FromSlash(u.Path)), nil
}
