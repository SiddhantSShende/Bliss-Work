// Derived from Aerion internal/email/sanitizer.go (Apache-2.0, see ../NOTICE.md).
// MODIFIED for BlissWork — substantially stricter. Aerion renders mail inside a
// sandboxed desktop webview and so allows <style>, <link>, <meta>, class/id/style
// attributes, data: URLs and remote images, and strips <script> with a regular
// expression before bluemonday runs. This code runs on a server whose output is
// stored and shown to other users, so the policy is allow-list only:
//
//   - no <style>/<link>/<meta>/<base>/<form>/<iframe>/<object>/<svg>/<script>,
//   - no style/class/id attributes (inline CSS is a tracking and UI-redress vector),
//   - URL schemes http(s) and mailto for links only; images only via cid: (an
//     attachment of the same message) — so remote images and tracking pixels
//     never load, and data: images cannot smuggle SVG script,
//   - every link gets rel="noopener noreferrer nofollow" and target="_blank".
//
// The renderer still puts the result in a sandboxed iframe: this is one layer.
package mimeparse

import (
	"html"
	"strings"
	"unicode/utf8"

	"github.com/microcosm-cc/bluemonday"
)

var htmlPolicy = buildPolicy()

func buildPolicy() *bluemonday.Policy {
	p := bluemonday.NewPolicy()
	p.AllowElements("div", "span", "p", "br", "hr", "wbr", "center",
		"h1", "h2", "h3", "h4", "h5", "h6",
		"b", "i", "u", "s", "strong", "em", "mark", "small", "sub", "sup", "del", "ins", "strike", "big", "tt",
		"abbr", "cite", "q", "kbd", "samp", "var", "code", "pre", "blockquote",
		"ul", "ol", "li", "dl", "dt", "dd",
		"table", "thead", "tbody", "tfoot", "tr", "th", "td", "caption", "colgroup", "col",
		"font", "address", "details", "summary", "time")

	p.AllowAttrs("href", "title").OnElements("a")
	p.AllowElements("a")
	p.AllowRelativeURLs(false)
	p.RequireNoFollowOnLinks(true)
	p.RequireNoReferrerOnLinks(true)
	p.AddTargetBlankToFullyQualifiedLinks(true)

	p.AllowAttrs("src", "alt", "title", "width", "height").OnElements("img")
	p.AllowElements("img")
	// One scheme list covers href and src; remote images are removed separately
	// in Sanitize, because bluemonday cannot scope schemes per element.
	p.AllowURLSchemes("http", "https", "mailto", "cid")

	p.AllowAttrs("align", "valign", "width", "height", "border", "cellpadding", "cellspacing", "bgcolor").
		OnElements("table", "td", "th", "tr", "tbody", "thead", "tfoot")
	p.AllowAttrs("colspan", "rowspan", "scope").OnElements("td", "th")
	p.AllowAttrs("color", "size", "face").OnElements("font")
	p.AllowAttrs("align").OnElements("div", "p", "h1", "h2", "h3", "h4", "h5", "h6", "center", "img")
	p.AllowAttrs("dir", "lang", "title").Globally()
	return p
}

// maxHTMLBytes bounds what the sanitizer is asked to chew on.
const maxHTMLBytes = 2 << 20

// SanitizeHTML returns a safe fragment, and whether the input had to be cut.
func SanitizeHTML(in string) (out string, truncated bool) {
	if len(in) > maxHTMLBytes {
		in = cutUTF8(in, maxHTMLBytes)
		truncated = true
	}
	out = htmlPolicy.Sanitize(in)
	out = stripNonCIDImages(out)
	return out, truncated
}

// stripNonCIDImages removes any <img> whose src is not cid:. bluemonday has
// already normalised the markup, so a simple tag walk is reliable here.
func stripNonCIDImages(s string) string {
	var b strings.Builder
	i := 0
	for {
		j := strings.Index(s[i:], "<img")
		if j < 0 {
			b.WriteString(s[i:])
			return b.String()
		}
		b.WriteString(s[i : i+j])
		end := strings.IndexByte(s[i+j:], '>')
		if end < 0 {
			return b.String() // unterminated tag: drop the remainder
		}
		tag := s[i+j : i+j+end+1]
		if strings.Contains(tag, `src="cid:`) {
			b.WriteString(tag)
		}
		i += j + end + 1
	}
}

var textPolicy = bluemonday.StrictPolicy()

// HTMLToText flattens HTML to plain text for snippets and search.
func HTMLToText(in string) string {
	if len(in) > maxHTMLBytes {
		in = cutUTF8(in, maxHTMLBytes)
	}
	// Block-level boundaries become spaces so "<p>a</p><p>b</p>" is not "ab".
	r := strings.NewReplacer("</p>", " ", "</div>", " ", "<br>", " ", "<br/>", " ", "<br />", " ", "</tr>", " ", "</li>", " ")
	t := html.UnescapeString(textPolicy.Sanitize(r.Replace(in)))
	return strings.Join(strings.Fields(t), " ")
}

func cutUTF8(s string, n int) string {
	if len(s) <= n {
		return s
	}
	for n > 0 && !utf8.RuneStart(s[n]) {
		n--
	}
	return s[:n]
}
