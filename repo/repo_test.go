package repo

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"sync"
	"testing"
)

func TestRefreshAndUpdate(t *testing.T) {
	aix, err := os.ReadFile("../source/testdata/en.tcbscans.aix")
	if err != nil {
		t.Fatal(err)
	}
	var mu sync.Mutex
	list := Repo{Name: "test", Sources: []Entry{{ID: "en.tcbscans", Name: "TCB Scans", Version: 6, DownloadURL: "tcb.aix"}}}
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		defer mu.Unlock()
		switch r.URL.Path {
		case "/index.min.json":
			json.NewEncoder(w).Encode(list)
		case "/tcb.aix":
			w.Write(aix)
		default:
			http.NotFound(w, r)
		}
	}))
	defer srv.Close()

	m := &Manager{Data: t.TempDir(), Client: srv.Client()}
	if _, err := m.Add(srv.URL); err != nil {
		t.Fatal(err)
	}
	ctx := context.Background()
	if _, err := m.Install(ctx, "en.tcbscans"); err != nil {
		t.Fatal(err)
	}

	mu.Lock()
	list.Sources[0].Version = 7
	list.Sources = append(list.Sources, Entry{ID: "en.new", Name: "New", Version: 1, DownloadURL: "new.aix"})
	mu.Unlock()

	rs, errs, err := m.Refresh()
	if err != nil || len(errs) > 0 {
		t.Fatal(err, errs)
	}
	if len(rs) != 1 || len(rs[0].Sources) != 2 {
		t.Fatalf("refresh did not pick up the new list: %+v", rs)
	}

	out, err := m.Update(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if u := out["updated"].([]string); len(u) != 1 || u[0] != "en.tcbscans" {
		t.Fatalf("updated = %v, errors = %v", u, out["errors"])
	}
	var inst Installed
	if b, err := os.ReadFile(m.SourceDir("en.tcbscans") + "/kinkoku.json"); err != nil {
		t.Fatal(err)
	} else if json.Unmarshal(b, &inst); inst.Version != 7 {
		t.Fatalf("installed version = %d, want 7", inst.Version)
	}
}
