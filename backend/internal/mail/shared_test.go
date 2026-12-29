package mail

import (
	"strings"
	"testing"
	"time"
	"uuid"

	"mailgate/internal/kernel"
)

// specs/005-share-links.

var shareLimits = Limits{File: 15 << 20, Link: 2 << 30, Space: 20 << 30, KeepDays: 30, KeepAfterDays: 7}

func sharedFile(now time.Time) *SharedFile {
	a := AttachmentInfo{ID: uuid.NewV7(), Name: "backup.zip", Size: 1000, Link: true}
	return NewSharedFile(a, &Draft{}, uuid.NewV7(), "token", shareLimits, now)
}

func TestSharedFileTimes(t *testing.T) {
	now := time.Date(2026, 12, 29, 23, 30, 0, 0, time.FixedZone("", 3600))
	f := sharedFile(now)
	if got := f.d.LastDay().Format(time.DateOnly); got != "2027-01-28" {
		t.Errorf("last day %s", got)
	}
	// Where the day ends last, at UTC-12, it is still the last day.
	end := time.Date(2027, 1, 28, 23, 59, 59, 0, time.FixedZone("", -12*3600))
	if !f.Available(end) || f.Available(end.Add(time.Second)) {
		t.Errorf("expires %v", f.d.ExpiresAt)
	}
	// Sent a week later, the time starts over, and downloads until then do
	// not count.
	f.Sent(1000, true, now)
	week := now.AddDate(0, 0, 7)
	if err := f.Renew(week); err != nil || f.d.LastDay().Format(time.DateOnly) != "2027-02-04" || f.d.Downloads != 0 || !f.d.DownloadedAt.IsZero() {
		t.Errorf("renewed: %+v %v", f.d, err)
	}
	if err := f.Renew(f.d.ExpiresAt); !kernel.Is(err, kernel.Precondition) {
		t.Errorf("renewed after the end: %v", err)
	}
}

func TestSharedFileDownloads(t *testing.T) {
	now := uploadStart
	type part struct {
		n     int64
		toEnd bool
	}
	for name, c := range map[string]struct {
		parts []part
		want  int
	}{
		"complete":                        {[]part{{1000, true}}, 1},
		"broken off":                      {[]part{{999, false}}, 0},
		"broken off and resumed":          {[]part{{600, false}, {400, true}}, 1},
		"only the end":                    {[]part{{10, true}}, 0},
		"tried again and again":           {[]part{{600, false}, {600, false}, {600, false}}, 0},
		"twice":                           {[]part{{1000, true}, {1000, true}}, 2},
		"complete, then the end again":    {[]part{{1000, true}, {10, true}}, 1},
		"broken off, then from the start": {[]part{{600, false}, {1000, true}}, 1},
	} {
		f := sharedFile(now)
		for _, p := range c.parts {
			f.Sent(p.n, p.toEnd, now)
		}
		want := "2027-01-28"
		if c.want > 0 {
			want = "2027-01-05"
		}
		if f.d.Downloads != c.want || f.d.LastDay().Format(time.DateOnly) != want {
			t.Errorf("%s: %d downloads, until %v", name, f.d.Downloads, f.d.LastDay())
		}
	}
	// A late download does not make the time longer, a second one neither.
	f := sharedFile(now)
	late := now.AddDate(0, 0, 28)
	f.Sent(1000, true, late)
	f.Sent(1000, true, late.AddDate(0, 0, 1))
	if f.d.LastDay().Format(time.DateOnly) != "2027-01-28" || !f.d.DownloadedAt.Equal(late) {
		t.Errorf("late: %+v", f.d)
	}
}

func TestStopSharing(t *testing.T) {
	now := uploadStart
	f := sharedFile(now)
	if err := f.End(kernel.Actor{ID: uuid.NewV7(), Connection: uuid.NewV7()}, now); !kernel.Is(err, kernel.Forbidden) || !f.Available(now) {
		t.Errorf("an agent: %v", err)
	}
	sent := &Draft{d: DraftData{State: StateSent}}
	if err := sent.CheckDelete([]*SharedFile{f}, now); !kernel.Is(err, kernel.Precondition) {
		t.Errorf("delete a sent draft with a link: %v", err)
	}
	if err := (&Draft{d: DraftData{State: StateDraft}}).CheckDelete([]*SharedFile{f}, now); err != nil {
		t.Errorf("delete an unsent one: %v", err)
	}
	owner := kernel.Actor{ID: uuid.NewV7()}
	if err := f.End(owner, now); err != nil || f.Available(now) {
		t.Errorf("the owner: %v", err)
	}
	if err := f.End(owner, now); !kernel.Is(err, kernel.Precondition) {
		t.Errorf("twice: %v", err)
	}
	if err := f.Renew(now); err == nil {
		t.Error("an ended file came back")
	}
	if err := sent.CheckDelete([]*SharedFile{f}, now); err != nil {
		t.Errorf("delete afterwards: %v", err)
	}
}

// Where a file goes depends on the size that is known before it comes.
func TestUploadForALink(t *testing.T) {
	file := uuid.NewV7()
	const large = 100 << 20
	for name, c := range map[string]struct {
		announced, size int64
		want            uuid.UUID
		most            int64
	}{
		"small":              {0, 15 << 20, uuid.Nil(), 15 << 20},
		"large":              {0, large, file, large},
		"size not known":     {0, -1, uuid.Nil(), 15 << 20},
		"only announced":     {large, -1, file, large},
		"the largest of all": {0, 2 << 30, file, 2 << 30},
	} {
		u, err := NewUpload(uuid.NewV7(), kernel.Actor{ID: uuid.NewV7()}, nil, "a.bin", "", c.announced, "", shareLimits, uploadStart)
		if err != nil {
			t.Fatal(err)
		}
		if err := u.Receive(c.size, file, shareLimits, uploadStart); err != nil || u.d.File != c.want {
			t.Errorf("%s: %v, file %v", name, err, u.d.File)
			continue
		}
		if err := u.fits(c.most, shareLimits); err != nil {
			t.Errorf("%s: %v", name, err)
		}
		if err := u.fits(c.most+1, shareLimits); !kernel.Is(err, kernel.Invalid) {
			t.Errorf("%s, one byte more: %v", name, err)
		}
		if err := u.Received(Incoming{}, c.most, someSum, shareLimits, uploadStart); err != nil {
			t.Errorf("%s: %v", name, err)
			continue
		}
		f, where, err := u.Use(uuid.NewV7(), "", uploadStart)
		if err != nil || f.Link != (c.want == file) || where != c.want || u.d.File != uuid.Nil() || u.d.Reserved != 0 {
			t.Errorf("%s: %+v %v %v", name, f, where, err)
		}
	}
	u, _ := NewUpload(uuid.NewV7(), kernel.Actor{}, nil, "a.bin", "", 0, "", shareLimits, uploadStart)
	if err := u.Receive(2<<30+1, file, shareLimits, uploadStart); err == nil || !strings.Contains(err.Error(), "larger than 2 GB") {
		t.Errorf("too large: %v", err)
	}
	// It gives up its file when it fails, and shows signs of life until then.
	_ = u.Receive(large, file, shareLimits, uploadStart)
	if u.Alive(uploadStart.Add(aliveEvery-1)) || !u.Alive(uploadStart.Add(aliveEvery)) {
		t.Error("signs of life")
	}
	if u.Failed(); u.d.File != uuid.Nil() || u.d.Reserved != 0 {
		t.Errorf("after a failure: %+v", u.d)
	}
}

func TestLinksInTheMail(t *testing.T) {
	link := func(name string, size int64, keep, after int) Link {
		l := shareLimits
		l.KeepDays, l.KeepAfterDays = keep, after
		f := NewSharedFile(AttachmentInfo{Name: name, Size: size}, &Draft{}, uuid.NewV7(), "T", l, uploadStart)
		return Link{URL: "https://m.test/f/T", SharedData: f.d}
	}
	for _, c := range []struct {
		name  string
		c     Content
		links []Link
		text  string
	}{
		{"none", Content{Text: "Hi\n"}, nil, "Hi\n"},
		{"English", Content{Text: "Hi Anna,\n\nthe backup is attached.\n\nJean\n"}, []Link{link("backup.zip", 3<<29, 30, 7)},
			"Hi Anna,\n\nthe backup is attached.\n\nJean\n\nDownload: backup.zip (1.5 GB)\nhttps://m.test/f/T\nAvailable until 28 January 2027, at most 7 days after the first download.\n"},
		{"German, two with the same time", Content{Text: "Hallo Anna,\n\nanbei die Fotos und das Video."}, []Link{link("a.zip", 100<<20, 60, 1), link("b.mp4", 20<<20+200<<10, 60, 1)},
			"Hallo Anna,\n\nanbei die Fotos und das Video.\n\nDownload: a.zip (100 MB)\nhttps://m.test/f/T\n\nDownload: b.mp4 (20.2 MB)\nhttps://m.test/f/T\nVerfügbar bis 27. Februar 2027, höchstens 1 Tag nach dem ersten Download.\n"},
		{"no shorter time after a download", Content{Text: "The file"}, []Link{link("a.zip", 100<<20, 7, 7)},
			"The file\n\nDownload: a.zip (100 MB)\nhttps://m.test/f/T\nAvailable until 5 January 2027.\n"},
	} {
		if text, htm := withLinks(c.c, c.links); text != c.text || htm != "" {
			t.Errorf("%s:\n%s%s", c.name, text, htm)
		}
	}
	_, htm := withLinks(Content{Text: "Hi", HTML: "<html><body><p>Hi</p></BODY></html>"}, []Link{link(`<img src=x>".zip`, 100<<20, 30, 7)})
	if !strings.Contains(htm, `<p>Hi</p><div`) || !strings.HasSuffix(htm, "</div></BODY></html>") ||
		!strings.Contains(htm, `<a href="https://m.test/f/T"><b>&lt;img src=x&gt;&#34;.zip</b></a> (100 MB)`) {
		t.Error(htm)
	}
}
