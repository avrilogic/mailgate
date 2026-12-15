package imap

import (
	"regexp"
	"strings"

	"golang.org/x/net/html"
)

var blocks = map[string]bool{
	"p": true, "div": true, "br": true, "tr": true, "li": true, "h1": true, "h2": true, "h3": true,
	"h4": true, "h5": true, "h6": true, "table": true, "blockquote": true, "pre": true, "hr": true,
	"section": true, "article": true, "header": true, "footer": true, "ul": true, "ol": true,
}

var (
	spaces = regexp.MustCompile(`[ \t\r\f\v]+`)
	lines  = regexp.MustCompile(`\n[ \t]*(\n[ \t]*)+`)
)

// htmlText turns an HTML mail into plain text for an agent: no scripts or
// styles, a line break for every block, links as "text <url>".
func htmlText(src string) string {
	z := html.NewTokenizer(strings.NewReader(src))
	var b strings.Builder
	skip := 0
	var href string
	for {
		switch z.Next() {
		case html.ErrorToken:
			out := spaces.ReplaceAllString(b.String(), " ")
			out = lines.ReplaceAllString(out, "\n\n")
			return strings.TrimSpace(out)
		case html.TextToken:
			if skip == 0 {
				b.WriteString(string(z.Text()))
			}
		case html.StartTagToken, html.SelfClosingTagToken:
			name, attr := z.TagName()
			tag := string(name)
			switch {
			case tag == "script" || tag == "style" || tag == "head" || tag == "title":
				skip++
			case tag == "a":
				href = ""
				for attr {
					var k, v []byte
					k, v, attr = z.TagAttr()
					if string(k) == "href" && strings.HasPrefix(string(v), "http") {
						href = string(v)
					}
				}
			case tag == "img":
				for attr {
					var k, v []byte
					k, v, attr = z.TagAttr()
					if string(k) == "alt" && len(v) > 0 && skip == 0 {
						b.WriteString("[" + string(v) + "]")
					}
				}
			case tag == "li" && skip == 0:
				b.WriteString("\n- ")
			case blocks[tag] && skip == 0:
				b.WriteString("\n")
			}
		case html.EndTagToken:
			name, _ := z.TagName()
			tag := string(name)
			switch {
			case tag == "script" || tag == "style" || tag == "head" || tag == "title":
				if skip > 0 {
					skip--
				}
			case tag == "a" && href != "" && skip == 0:
				b.WriteString(" <" + href + ">")
				href = ""
			case blocks[tag] && skip == 0:
				b.WriteString("\n")
			}
		}
	}
}
