(function() {
	var e = Object.defineProperty, t = (t, n) => {
		let r = {};
		for (var o in t) e(r, o, {
			get: t[o],
			enumerable: !0
		});
		return n || e(r, Symbol.toStringTag, { value: "Module" }), r;
	};
	function n(e) {
		if (1 !== [...e].length) throw new Error(`Expected "${e}" to be a single code point`);
		return e.codePointAt(0);
	}
	const r = /* @__PURE__ */ new Set([
		"alnum",
		"alpha",
		"ascii",
		"blank",
		"cntrl",
		"digit",
		"graph",
		"lower",
		"print",
		"punct",
		"space",
		"upper",
		"word",
		"xdigit"
	]), o = String.raw;
	function s(e, t) {
		if (null == e) throw new Error(t ?? "Value expected");
		return e;
	}
	const a = o`\[\^?`, i = `c.? | C(?:-.?)?|${o`[pP]\{(?:\^?[-\x20_]*[A-Za-z][-\x20\w]*\})?`}|${o`x[89A-Fa-f]\p{AHex}(?:\\x[89A-Fa-f]\p{AHex})*`}|${o`u(?:\p{AHex}{4})? | x\{[^\}]*\}? | x\p{AHex}{0,2}`}|${o`o\{[^\}]*\}?`}|${o`\d{1,3}`}`, l = /[?*+][?+]?|\{(?:\d+(?:,\d*)?|,\d+)\}\??/, c = new RegExp(o`
  \\ (?:
    ${i}
    | [gk]<[^>]*>?
    | [gk]'[^']*'?
    | .
  )
  | \( (?:
    \? (?:
      [:=!>({]
      | <[=!]
      | <[^>]*>
      | '[^']*'
      | ~\|?
      | #(?:[^)\\]|\\.?)*
      | [^:)]*[:)]
    )?
    | \*[^\)]*\)?
  )?
  | (?:${l.source})+
  | ${a}
  | .
`.replace(/\s+/g, ""), "gsu"), u = new RegExp(o`
  \\ (?:
    ${i}
    | .
  )
  | \[:(?:\^?\p{Alpha}+|\^):\]
  | ${a}
  | &&
  | .
`.replace(/\s+/g, ""), "gsu");
	function h(e, t = {}) {
		const r = {
			flags: "",
			...t,
			rules: {
				captureGroup: !1,
				singleline: !1,
				...t.rules
			}
		};
		if ("string" != typeof e) throw new Error("String expected as pattern");
		const s = function(e) {
			const t = {
				ignoreCase: !1,
				dotAll: !1,
				extended: !1,
				digitIsAscii: !1,
				posixIsAscii: !1,
				spaceIsAscii: !1,
				wordIsAscii: !1,
				textSegmentMode: null
			};
			for (let n = 0; n < e.length; n++) {
				const r = e[n];
				if (!"imxDPSWy".includes(r)) throw new Error(`Invalid flag "${r}"`);
				if ("y" !== r) t[{
					i: "ignoreCase",
					m: "dotAll",
					x: "extended",
					D: "digitIsAscii",
					P: "posixIsAscii",
					S: "spaceIsAscii",
					W: "wordIsAscii"
				}[r]] = !0;
				else {
					if (!/^y{[gw]}/.test(e.slice(n))) throw new Error("Invalid or unspecified flag \"y\" mode");
					t.textSegmentMode = "g" === e[n + 2] ? "grapheme" : "word", n += 3;
				}
			}
			return t;
		}(r.flags), a = [s.extended], i = {
			captureGroup: r.rules.captureGroup,
			getCurrentModX: () => a.at(-1),
			numOpenGroups: 0,
			popModX() {
				a.pop();
			},
			pushModX(e) {
				a.push(e);
			},
			replaceCurrentModX(e) {
				a[a.length - 1] = e;
			},
			singleline: r.rules.singleline
		};
		let l, u = [];
		for (c.lastIndex = 0; l = c.exec(e);) {
			const t = p(i, e, l[0], c.lastIndex);
			t.tokens ? u.push(...t.tokens) : t.token && u.push(t.token), void 0 !== t.lastIndex && (c.lastIndex = t.lastIndex);
		}
		const h = [];
		let d = 0;
		u.filter((e) => "GroupOpen" === e.type).forEach((e) => {
			"capturing" === e.kind ? e.number = ++d : "(" === e.raw && h.push(e);
		}), d || h.forEach((e, t) => {
			e.kind = "capturing", e.number = t + 1;
		});
		const g = d || h.length;
		return {
			tokens: u.map((e) => "EscapedNumber" === e.type ? function(e, t) {
				const { raw: r, inCharClass: s } = e, a = r.slice(1);
				if (!s && ("0" !== a && 1 === a.length || "0" !== a[0] && +a <= t)) return [y(r)];
				const i = [], l = a.match(/^[0-7]+|\d/g);
				for (let c = 0; c < l.length; c++) {
					const e = l[c];
					let t;
					if (0 === c && "8" !== e && "9" !== e) {
						if (t = parseInt(e, 8), t > 127) throw new Error(o`Octal encoded byte above 177 unsupported "${r}"`);
					} else t = n(e);
					i.push(b(t, (0 === c ? "\\" : "") + e));
				}
				return i;
			}(e, g) : e).flat(),
			flags: s
		};
	}
	function p(e, t, r, s) {
		const [a, i] = r;
		if ("[" === r || "[^" === r) {
			const e = function(e, t, n) {
				const r = [k("^" === t[1], t)];
				let o, s = 1;
				for (u.lastIndex = n; o = u.exec(e);) {
					const e = o[0];
					if ("[" === e[0] && ":" !== e[1]) s++, r.push(k("^" === e[1], e));
					else if ("]" === e) {
						if ("CharacterClassOpen" === r.at(-1).type) r.push(b(93, e));
						else if (s--, r.push(w(e)), !s) break;
					} else {
						const t = d(e);
						Array.isArray(t) ? r.push(...t) : r.push(t);
					}
				}
				return {
					tokens: r,
					lastIndex: u.lastIndex || e.length
				};
			}(t, r, s);
			return {
				tokens: e.tokens,
				lastIndex: e.lastIndex
			};
		}
		if ("\\" === a) {
			if ("AbBGyYzZ".includes(i)) return { token: m(r, r) };
			if (/^\\g[<']/.test(r)) {
				if (!/^\\g(?:<[^>]+>|'[^']+')$/.test(r)) throw new Error(`Invalid group name "${r}"`);
				return { token: x(r) };
			}
			if (/^\\k[<']/.test(r)) {
				if (!/^\\k(?:<[^>]+>|'[^']+')$/.test(r)) throw new Error(`Invalid group name "${r}"`);
				return { token: y(r) };
			}
			if ("K" === i) return { token: C("keep", r) };
			if ("N" === i || "R" === i) return { token: _("newline", r, { negate: "N" === i }) };
			if ("O" === i) return { token: _("any", r) };
			if ("X" === i) return { token: _("text_segment", r) };
			const e = g(r, { inCharClass: !1 });
			return Array.isArray(e) ? { tokens: e } : { token: e };
		}
		if ("(" === a) {
			if ("*" === i) return { token: I(r) };
			if ("(?{" === r) throw new Error(`Unsupported callout "${r}"`);
			if (r.startsWith("(?#")) {
				if (")" !== t[s]) throw new Error("Unclosed comment group \"(?#\"");
				return { lastIndex: s + 1 };
			}
			if (/^\(\?[-imx]+[:)]$/.test(r)) return { token: N(r, e) };
			if (e.pushModX(e.getCurrentModX()), e.numOpenGroups++, "(" === r && !e.captureGroup || "(?:" === r) return { token: v("group", r) };
			if ("(?>" === r) return { token: v("atomic", r) };
			if ("(?=" === r || "(?!" === r || "(?<=" === r || "(?<!" === r) return { token: v("<" === r[2] ? "lookbehind" : "lookahead", r, { negate: r.endsWith("!") }) };
			if ("(" === r && e.captureGroup || r.startsWith("(?<") && r.endsWith(">") || r.startsWith("(?'") && r.endsWith("'")) return { token: v("capturing", r, { ..."(" !== r && { name: r.slice(3, -1) } }) };
			if (r.startsWith("(?~")) {
				if ("(?~|" === r) throw new Error(`Unsupported absence function kind "${r}"`);
				return { token: v("absence_repeater", r) };
			}
			throw "(?(" === r ? /* @__PURE__ */ new Error(`Unsupported conditional "${r}"`) : /* @__PURE__ */ new Error(`Invalid or unsupported group option "${r}"`);
		}
		if (")" === r) {
			if (e.popModX(), e.numOpenGroups--, e.numOpenGroups < 0) throw new Error("Unmatched \")\"");
			return { token: S(r) };
		}
		if (e.getCurrentModX()) {
			if ("#" === r) {
				const e = t.indexOf("\n", s);
				return { lastIndex: -1 === e ? t.length : e };
			}
			if (/^\s$/.test(r)) {
				const e = /\s+/y;
				return e.lastIndex = s, { lastIndex: e.exec(t) ? e.lastIndex : s };
			}
		}
		return "." === r ? { token: _("dot", r) } : "^" === r || "$" === r ? { token: m(e.singleline ? {
			"^": o`\A`,
			$: o`\Z`
		}[r] : r, r) } : "|" === r ? { token: f(r) } : l.test(r) ? { tokens: $(r) } : { token: b(n(r), r) };
	}
	function d(e) {
		if ("\\" === e[0]) return g(e, { inCharClass: !0 });
		if ("[" === e[0]) {
			const t = /\[:(?<negate>\^?)(?<name>[a-z]+):\]/.exec(e);
			if (!t || !r.has(t.groups.name)) throw new Error(`Invalid POSIX class "${e}"`);
			return _("posix", e, {
				value: t.groups.name,
				negate: !!t.groups.negate
			});
		}
		return "-" === e ? function(e) {
			return {
				type: "CharacterClassHyphen",
				raw: e
			};
		}(e) : "&&" === e ? function(e) {
			return {
				type: "CharacterClassIntersector",
				raw: e
			};
		}(e) : b(n(e), e);
	}
	function g(e, { inCharClass: t }) {
		const r = e[1];
		if ("c" === r || "C" === r) return function(e) {
			const t = "c" === e[1] ? e[2] : e[3];
			if (!t || !/[A-Za-z]/.test(t)) throw new Error(`Unsupported control character "${e}"`);
			return b(n(t.toUpperCase()) - 64, e);
		}(e);
		if ("dDhHsSwW".includes(r)) return function(e) {
			const t = e[1].toLowerCase();
			return _({
				d: "digit",
				h: "hex",
				s: "space",
				w: "word"
			}[t], e, { negate: e[1] !== t });
		}(e);
		if (e.startsWith(o`\o{`)) throw new Error(`Incomplete, invalid, or unsupported octal code point "${e}"`);
		if (/^\\[pP]\{/.test(e)) {
			if (3 === e.length) throw new Error(`Incomplete or invalid Unicode property "${e}"`);
			return function(e) {
				const { p: t, neg: n, value: r } = /^\\(?<p>[pP])\{(?<neg>\^?)(?<value>[^}]+)/.exec(e).groups;
				return _("property", e, {
					value: r,
					negate: "P" === t && !n || "p" === t && !!n
				});
			}(e);
		}
		if (/^\\x[89A-Fa-f]\p{AHex}/u.test(e)) try {
			const t = e.split(/\\x/).slice(1).map((e) => parseInt(e, 16)), r = new TextDecoder("utf-8", {
				ignoreBOM: !0,
				fatal: !0
			}).decode(new Uint8Array(t)), o = new TextEncoder();
			return [...r].map((e) => {
				const t = [...o.encode(e)].map((e) => `\\x${e.toString(16)}`).join("");
				return b(n(e), t);
			});
		} catch {
			throw new Error(`Multibyte code "${e}" incomplete or invalid in Oniguruma`);
		}
		if ("u" === r || "x" === r) return b(function(e) {
			if (/^(?:\\u(?!\p{AHex}{4})|\\x(?!\p{AHex}{1,2}|\{\p{AHex}{1,8}\}))/u.test(e)) throw new Error(`Incomplete or invalid escape "${e}"`);
			const t = "{" === e[2] ? /^\\x\{\s*(?<hex>\p{AHex}+)/u.exec(e).groups.hex : e.slice(2);
			return parseInt(t, 16);
		}(e), e);
		if (E.has(r)) return b(E.get(r), e);
		if (/\d/.test(r)) return function(e, t) {
			return {
				type: "EscapedNumber",
				inCharClass: e,
				raw: t
			};
		}(t, e);
		if ("\\" === e) throw new Error(o`Incomplete escape "\"`);
		if ("M" === r) throw new Error(`Unsupported meta "${e}"`);
		if (2 === [...e].length) return b(e.codePointAt(1), e);
		throw new Error(`Unexpected escape "${e}"`);
	}
	function f(e) {
		return {
			type: "Alternator",
			raw: e
		};
	}
	function m(e, t) {
		return {
			type: "Assertion",
			kind: e,
			raw: t
		};
	}
	function y(e) {
		return {
			type: "Backreference",
			raw: e
		};
	}
	function b(e, t) {
		return {
			type: "Character",
			value: e,
			raw: t
		};
	}
	function w(e) {
		return {
			type: "CharacterClassClose",
			raw: e
		};
	}
	function k(e, t) {
		return {
			type: "CharacterClassOpen",
			negate: e,
			raw: t
		};
	}
	function _(e, t, n = {}) {
		return {
			type: "CharacterSet",
			kind: e,
			...n,
			raw: t
		};
	}
	function C(e, t, n = {}) {
		return "keep" === e ? {
			type: "Directive",
			kind: e,
			raw: t
		} : {
			type: "Directive",
			kind: e,
			flags: s(n.flags),
			raw: t
		};
	}
	function S(e) {
		return {
			type: "GroupClose",
			raw: e
		};
	}
	function v(e, t, n = {}) {
		return {
			type: "GroupOpen",
			kind: e,
			...n,
			raw: t
		};
	}
	function x(e) {
		return {
			type: "Subroutine",
			raw: e
		};
	}
	const A = /* @__PURE__ */ new Set([
		"COUNT",
		"CMP",
		"ERROR",
		"FAIL",
		"MAX",
		"MISMATCH",
		"SKIP",
		"TOTAL_COUNT"
	]), E = /* @__PURE__ */ new Map([
		["a", 7],
		["b", 8],
		["e", 27],
		["f", 12],
		["n", 10],
		["r", 13],
		["t", 9],
		["v", 11]
	]);
	function N(e, t) {
		let { on: n, off: r } = /^\(\?(?<on>[imx]*)(?:-(?<off>[-imx]*))?/.exec(e).groups;
		r ??= "";
		const o = (t.getCurrentModX() || n.includes("x")) && !r.includes("x"), s = L(n), a = L(r), i = {};
		if (s && (i.enable = s), a && (i.disable = a), e.endsWith(")")) return t.replaceCurrentModX(o), C("flags", e, { flags: i });
		if (e.endsWith(":")) return t.pushModX(o), t.numOpenGroups++, v("group", e, { ...(s || a) && { flags: i } });
		throw new Error(`Unexpected flag modifier "${e}"`);
	}
	function I(e) {
		const t = /\(\*(?<name>[A-Za-z_]\w*)?(?:\[(?<tag>(?:[A-Za-z_]\w*)?)\])?(?:\{(?<args>[^}]*)\})?\)/.exec(e);
		if (!t) throw new Error(`Incomplete or invalid named callout "${e}"`);
		const { name: n, tag: r, args: o } = t.groups;
		if (!n) throw new Error(`Invalid named callout "${e}"`);
		if ("" === r) throw new Error(`Named callout tag with empty value not allowed "${e}"`);
		const s = o ? o.split(",").filter((e) => "" !== e).map((e) => /^[+-]?\d+$/.test(e) ? +e : e) : [], [a, i, l] = s, c = A.has(n) ? n.toLowerCase() : "custom";
		switch (c) {
			case "fail":
			case "mismatch":
			case "skip":
				if (s.length > 0) throw new Error(`Named callout arguments not allowed "${s}"`);
				break;
			case "error":
				if (s.length > 1) throw new Error(`Named callout allows only one argument "${s}"`);
				if ("string" == typeof a) throw new Error(`Named callout argument must be a number "${a}"`);
				break;
			case "max":
				if (!s.length || s.length > 2) throw new Error(`Named callout must have one or two arguments "${s}"`);
				if ("string" == typeof a && !/^[A-Za-z_]\w*$/.test(a)) throw new Error(`Named callout argument one must be a tag or number "${a}"`);
				if (2 === s.length && ("number" == typeof i || !/^[<>X]$/.test(i))) throw new Error(`Named callout optional argument two must be '<', '>', or 'X' "${i}"`);
				break;
			case "count":
			case "total_count":
				if (s.length > 1) throw new Error(`Named callout allows only one argument "${s}"`);
				if (1 === s.length && ("number" == typeof a || !/^[<>X]$/.test(a))) throw new Error(`Named callout optional argument must be '<', '>', or 'X' "${a}"`);
				break;
			case "cmp":
				if (3 !== s.length) throw new Error(`Named callout must have three arguments "${s}"`);
				if ("string" == typeof a && !/^[A-Za-z_]\w*$/.test(a)) throw new Error(`Named callout argument one must be a tag or number "${a}"`);
				if ("number" == typeof i || !/^(?:[<>!=]=|[<>])$/.test(i)) throw new Error(`Named callout argument two must be '==', '!=', '>', '<', '>=', or '<=' "${i}"`);
				if ("string" == typeof l && !/^[A-Za-z_]\w*$/.test(l)) throw new Error(`Named callout argument three must be a tag or number "${l}"`);
				break;
			case "custom": throw new Error(`Undefined callout name "${n}"`);
			default: throw new Error(`Unexpected named callout kind "${c}"`);
		}
		return function(e, t, n, r) {
			return {
				type: "NamedCallout",
				kind: e,
				tag: t,
				arguments: n,
				raw: r
			};
		}(c, r ?? null, o?.split(",") ?? null, e);
	}
	function P(e) {
		let t, n, r = null;
		if ("{" === e[0]) {
			const { minStr: o, maxStr: s } = /^\{(?<minStr>\d*)(?:,(?<maxStr>\d*))?/.exec(e).groups, a = 1e5;
			if (+o > a || s && +s > a) throw new Error("Quantifier value unsupported in Oniguruma");
			if (t = +o, n = void 0 === s ? +o : "" === s ? 1 / 0 : +s, t > n && (r = "possessive", [t, n] = [n, t]), e.endsWith("?")) {
				if ("possessive" === r) throw new Error("Unsupported possessive interval quantifier chain with \"?\"");
				r = "lazy";
			} else r || (r = "greedy");
		} else t = "+" === e[0] ? 1 : 0, n = "?" === e[0] ? 1 : 1 / 0, r = "+" === e[1] ? "possessive" : "?" === e[1] ? "lazy" : "greedy";
		return function(e, t, n, r) {
			return {
				type: "Quantifier",
				kind: e,
				min: t,
				max: n,
				raw: r
			};
		}(r, t, n, e);
	}
	function L(e) {
		const t = {};
		return e.includes("i") && (t.ignoreCase = !0), e.includes("m") && (t.dotAll = !0), e.includes("x") && (t.extended = !0), Object.keys(t).length ? t : null;
	}
	function $(e) {
		const t = [], n = new RegExp(l, "gy");
		let r;
		for (; r = n.exec(e);) {
			const e = r[0];
			if ("{" === e[0]) {
				const r = /^\{(?<min>\d+),(?<max>\d+)\}\??$/.exec(e);
				if (r) {
					const { min: o, max: s } = r.groups;
					if (+o > +s && e.endsWith("?")) {
						n.lastIndex--, t.push(P(e.slice(0, -1)));
						continue;
					}
				}
			}
			t.push(P(e));
		}
		return t;
	}
	function R(e, t) {
		if (!Array.isArray(e.body)) throw new Error("Expected node with body array");
		if (1 !== e.body.length) return !1;
		const n = e.body[0];
		return !t || Object.keys(t).every((e) => t[e] === n[e]);
	}
	const M = /* @__PURE__ */ new Set([
		"AbsenceFunction",
		"Backreference",
		"CapturingGroup",
		"Character",
		"CharacterClass",
		"CharacterSet",
		"Group",
		"Quantifier",
		"Subroutine"
	]);
	function T(e, t = {}) {
		const r = {
			flags: "",
			normalizeUnknownPropertyNames: !1,
			skipBackrefValidation: !1,
			skipLookbehindValidation: !1,
			skipPropertyNameValidation: !1,
			unicodePropertyMap: null,
			...t,
			rules: {
				captureGroup: !1,
				singleline: !1,
				...t.rules
			}
		}, s = h(e, {
			flags: r.flags,
			rules: {
				captureGroup: r.rules.captureGroup,
				singleline: r.rules.singleline
			}
		}), a = (e, t) => {
			const r = s.tokens[i.nextIndex];
			switch (i.parent = e, i.nextIndex++, r.type) {
				case "Alternator": return D();
				case "Assertion": return O(r);
				case "Backreference": return function({ raw: e }, t) {
					const n = /^\\k[<']/.test(e), r = n ? e.slice(3, -1) : e.slice(1), o = (n, r = !1) => {
						const o = t.capturingGroups.length;
						let s = !1;
						if (n > o) {
							if (!t.skipBackrefValidation) throw new Error(`Not enough capturing groups defined to the left "${e}"`);
							s = !0;
						}
						return t.hasNumberedRef = !0, U(r ? o + 1 - n : n, { orphan: s });
					};
					if (n) {
						const n = /^(?<sign>-?)0*(?<num>[1-9]\d*)$/.exec(r);
						if (n) return o(+n.groups.num, !!n.groups.sign);
						if (/[-+]/.test(r)) throw new Error(`Invalid backref name "${e}"`);
						if (!t.namedGroupsByName.has(r)) throw new Error(`Group name not defined to the left "${e}"`);
						return U(r);
					}
					return o(+r);
				}(r, i);
				case "Character": return W(r.value, { useLastValid: !!t.isCheckingRangeEnd });
				case "CharacterClassHyphen": return function(e, t, r) {
					const { tokens: o, walk: s } = t, a = t.parent, i = a.body.at(-1), l = o[t.nextIndex];
					if (!r.isCheckingRangeEnd && i && "CharacterClass" !== i.type && "CharacterClassRange" !== i.type && l && "CharacterClassOpen" !== l.type && "CharacterClassClose" !== l.type && "CharacterClassIntersector" !== l.type) {
						const e = s(a, {
							...r,
							isCheckingRangeEnd: !0
						});
						if ("Character" === i.type && "Character" === e.type) return a.body.pop(), function(e, t) {
							if (t.value < e.value) throw new Error("Character class range out of order");
							return {
								type: "CharacterClassRange",
								min: e,
								max: t
							};
						}(i, e);
						throw new Error("Invalid character class range");
					}
					return W(n("-"));
				}(0, i, t);
				case "CharacterClassOpen": return function({ negate: e }, t, n) {
					const { tokens: r, walk: o } = t, s = r[t.nextIndex], a = [z()];
					let i = re(s);
					for (; "CharacterClassClose" !== i.type;) {
						if ("CharacterClassIntersector" === i.type) a.push(z()), t.nextIndex++;
						else {
							const e = a.at(-1);
							e.body.push(o(e, n));
						}
						i = re(r[t.nextIndex], s);
					}
					const l = z({ negate: e });
					return 1 === a.length ? l.body = a[0].body : (l.kind = "intersection", l.body = a.map((e) => 1 === e.body.length ? e.body[0] : e)), t.nextIndex++, l;
				}(r, i, t);
				case "CharacterSet": return G(r, i);
				case "Directive": return H(r.kind, { flags: r.flags });
				case "GroupOpen": return function(e, t, n) {
					const { tokens: r, capturingGroups: o, namedGroupsByName: s, skipLookbehindValidation: a, walk: i } = t, l = function({ flags: e, kind: t, name: n, negate: r, number: o }) {
						switch (t) {
							case "absence_repeater": return function(e, t) {
								if ("repeater" !== e) throw new Error(`Unexpected absence function kind "${e}"`);
								return {
									type: "AbsenceFunction",
									kind: e,
									body: Y(t?.body)
								};
							}("repeater");
							case "atomic": return V({ atomic: !0 });
							case "capturing": return j(o, { name: n });
							case "group": return V({ flags: e });
							case "lookahead":
							case "lookbehind": return X({
								behind: "lookbehind" === t,
								negate: r
							});
							default: throw new Error(`Unexpected group kind "${t}"`);
						}
					}(e), c = "AbsenceFunction" === l.type, u = te(l), h = u && l.negate;
					if ("CapturingGroup" === l.type && (o.push(l), l.name && function(e, t, n) {
						return e.has(t) || e.set(t, n), e.get(t);
					}(s, l.name, []).push(l)), c && n.isInAbsenceFunction) throw new Error("Nested absence function not supported by Oniguruma");
					let p = oe(r[t.nextIndex]);
					for (; "GroupClose" !== p.type;) {
						if ("Alternator" === p.type) l.body.push(D()), t.nextIndex++;
						else {
							const e = l.body.at(-1), t = i(e, {
								...n,
								isInAbsenceFunction: n.isInAbsenceFunction || c,
								isInLookbehind: n.isInLookbehind || u,
								isInNegLookbehind: n.isInNegLookbehind || h
							});
							if (e.body.push(t), (u || n.isInLookbehind) && !a) {
								const e = "Lookbehind includes a pattern not allowed by Oniguruma";
								if (h || n.isInNegLookbehind) {
									if (ee(t) || "CapturingGroup" === t.type) throw new Error(e);
								} else if (ee(t) || te(t) && t.negate) throw new Error(e);
							}
						}
						p = oe(r[t.nextIndex]);
					}
					return t.nextIndex++, l;
				}(r, i, t);
				case "NamedCallout": return function(e, t, n) {
					return {
						type: "NamedCallout",
						kind: e,
						tag: t,
						arguments: n
					};
				}(r.kind, r.tag, r.arguments);
				case "Quantifier": return B(r, i);
				case "Subroutine": return function({ raw: e }, t) {
					const { capturingGroups: n, subroutines: r } = t;
					let o = e.slice(3, -1);
					const s = /^(?<sign>[-+]?)0*(?<num>[1-9]\d*)$/.exec(o);
					if (s) {
						const e = +s.groups.num, r = n.length;
						if (t.hasNumberedRef = !0, o = {
							"": e,
							"+": r + e,
							"-": r + 1 - e
						}[s.groups.sign], o < 1) throw new Error("Invalid subroutine number");
					} else "0" === o && (o = 0);
					const a = Z(o);
					return r.push(a), a;
				}(r, i);
				default: throw new Error(`Unexpected token type "${r.type}"`);
			}
		}, i = {
			capturingGroups: [],
			hasNumberedRef: !1,
			namedGroupsByName: /* @__PURE__ */ new Map(),
			nextIndex: 0,
			normalizeUnknownPropertyNames: r.normalizeUnknownPropertyNames,
			parent: null,
			skipBackrefValidation: r.skipBackrefValidation,
			skipLookbehindValidation: r.skipLookbehindValidation,
			skipPropertyNameValidation: r.skipPropertyNameValidation,
			subroutines: [],
			tokens: s.tokens,
			unicodePropertyMap: r.unicodePropertyMap,
			walk: a
		}, l = function(e, t) {
			return {
				type: "Regex",
				body: Y(t?.body),
				flags: e
			};
		}(function(e) {
			return {
				type: "Flags",
				...e
			};
		}(s.flags));
		let c = l.body[0];
		for (; i.nextIndex < s.tokens.length;) {
			const e = a(c, {});
			"Alternative" === e.type ? (l.body.push(e), c = e) : c.body.push(e);
		}
		const { capturingGroups: u, hasNumberedRef: p, namedGroupsByName: d, subroutines: g } = i;
		if (p && d.size && !r.rules.captureGroup) throw new Error("Numbered backref/subroutine not allowed when using named capture");
		for (const { ref: n } of g) if ("number" == typeof n) {
			if (n > u.length) throw new Error("Subroutine uses a group number that's not defined");
			n && (u[n - 1].isSubroutined = !0);
		} else {
			if (!d.has(n)) throw new Error(o`Subroutine uses a group name that's not defined "\g<${n}>"`);
			if (d.get(n).length > 1) throw new Error(o`Subroutine uses a duplicate group name "\g<${n}>"`);
			d.get(n)[0].isSubroutined = !0;
		}
		return l;
	}
	function O({ kind: e }) {
		return F(s({
			"^": "line_start",
			$: "line_end",
			"\\A": "string_start",
			"\\b": "word_boundary",
			"\\B": "word_boundary",
			"\\G": "search_start",
			"\\y": "text_segment_boundary",
			"\\Y": "text_segment_boundary",
			"\\z": "string_end",
			"\\Z": "string_end_newline"
		}[e], `Unexpected assertion kind "${e}"`), { negate: e === o`\B` || e === o`\Y` });
	}
	function G({ kind: e, negate: t, value: n }, o) {
		const { normalizeUnknownPropertyNames: s, skipPropertyNameValidation: a, unicodePropertyMap: i } = o;
		if ("property" === e) {
			const o = ne(n);
			if (!r.has(o) || i?.has(o)) return Q(n, {
				negate: t,
				normalizeUnknownPropertyNames: s,
				skipPropertyNameValidation: a,
				unicodePropertyMap: i
			});
			e = "posix", n = o;
		}
		return "posix" === e ? function(e, t) {
			const n = !!t?.negate;
			if (!r.has(e)) throw new Error(`Invalid POSIX class "${e}"`);
			return {
				type: "CharacterSet",
				kind: "posix",
				value: e,
				negate: n
			};
		}(n, { negate: t }) : q(e, { negate: t });
	}
	function B({ kind: e, min: t, max: n }, r) {
		const o = r.parent, s = o.body.at(-1);
		if (!s || !function(e) {
			return M.has(e.type);
		}(s)) throw new Error("Quantifier requires a repeatable token");
		const a = K(e, t, n, s);
		return o.body.pop(), a;
	}
	function D(e) {
		return {
			type: "Alternative",
			body: J(e?.body)
		};
	}
	function F(e, t) {
		const n = {
			type: "Assertion",
			kind: e
		};
		return ("word_boundary" === e || "text_segment_boundary" === e) && (n.negate = !!t?.negate), n;
	}
	function U(e, t) {
		const n = !!t?.orphan;
		return {
			type: "Backreference",
			ref: e,
			...n && { orphan: n }
		};
	}
	function j(e, t) {
		const n = {
			name: void 0,
			isSubroutined: !1,
			...t
		};
		if (void 0 !== n.name && !function(e) {
			return /^[\p{Alpha}\p{Pc}][^)]*$/u.test(e);
		}(n.name)) throw new Error(`Group name "${n.name}" invalid in Oniguruma`);
		return {
			type: "CapturingGroup",
			number: e,
			...n.name && { name: n.name },
			...n.isSubroutined && { isSubroutined: n.isSubroutined },
			body: Y(t?.body)
		};
	}
	function W(e, t) {
		const n = {
			useLastValid: !1,
			...t
		};
		if (e > 1114111) {
			const t = e.toString(16);
			if (!n.useLastValid) throw e > 1310719 ? /* @__PURE__ */ new Error(`Invalid code point out of range "\\x{${t}}"`) : /* @__PURE__ */ new Error(`Invalid code point out of range in JS "\\x{${t}}"`);
			e = 1114111;
		}
		return {
			type: "Character",
			value: e
		};
	}
	function z(e) {
		const t = {
			kind: "union",
			negate: !1,
			...e
		};
		return {
			type: "CharacterClass",
			kind: t.kind,
			negate: t.negate,
			body: J(e?.body)
		};
	}
	function q(e, t) {
		const n = !!t?.negate, r = {
			type: "CharacterSet",
			kind: e
		};
		return ("digit" === e || "hex" === e || "newline" === e || "space" === e || "word" === e) && (r.negate = n), ("text_segment" === e || "newline" === e && !n) && (r.variableLength = !0), r;
	}
	function H(e, t = {}) {
		if ("keep" === e) return {
			type: "Directive",
			kind: e
		};
		if ("flags" === e) return {
			type: "Directive",
			kind: e,
			flags: s(t.flags)
		};
		throw new Error(`Unexpected directive kind "${e}"`);
	}
	function V(e) {
		const t = e?.atomic, n = e?.flags;
		if (t && n) throw new Error("Atomic group cannot have flags");
		return {
			type: "Group",
			...t && { atomic: t },
			...n && { flags: n },
			body: Y(e?.body)
		};
	}
	function X(e) {
		const t = {
			behind: !1,
			negate: !1,
			...e
		};
		return {
			type: "LookaroundAssertion",
			kind: t.behind ? "lookbehind" : "lookahead",
			negate: t.negate,
			body: Y(e?.body)
		};
	}
	function K(e, t, n, r) {
		if (t > n) throw new Error("Invalid reversed quantifier range");
		return {
			type: "Quantifier",
			kind: e,
			min: t,
			max: n,
			body: r
		};
	}
	function Z(e) {
		return {
			type: "Subroutine",
			ref: e
		};
	}
	function Q(e, t) {
		const n = {
			negate: !1,
			normalizeUnknownPropertyNames: !1,
			skipPropertyNameValidation: !1,
			unicodePropertyMap: null,
			...t
		};
		let r = n.unicodePropertyMap?.get(ne(e));
		if (!r) {
			if (n.normalizeUnknownPropertyNames) r = function(e) {
				return e.trim().replace(/[- _]+/g, "_").replace(/[A-Z][a-z]+(?=[A-Z])/g, "$&_").replace(/[A-Za-z]+/g, (e) => e[0].toUpperCase() + e.slice(1).toLowerCase());
			}(e);
			else if (n.unicodePropertyMap && !n.skipPropertyNameValidation) throw new Error(o`Invalid Unicode property "\p{${e}}"`);
		}
		return {
			type: "CharacterSet",
			kind: "property",
			value: r ?? e,
			negate: n.negate
		};
	}
	function Y(e) {
		if (void 0 === e) e = [D()];
		else if (!Array.isArray(e) || !e.length || !e.every((e) => "Alternative" === e.type)) throw new Error("Invalid body; expected array of one or more Alternative nodes");
		return e;
	}
	function J(e) {
		if (void 0 === e) e = [];
		else if (!Array.isArray(e) || !e.every((e) => !!e.type)) throw new Error("Invalid body; expected array of nodes");
		return e;
	}
	function ee(e) {
		return "LookaroundAssertion" === e.type && "lookahead" === e.kind;
	}
	function te(e) {
		return "LookaroundAssertion" === e.type && "lookbehind" === e.kind;
	}
	function ne(e) {
		return e.replace(/[- _]+/g, "").toLowerCase();
	}
	function re(e, t) {
		return s(e, ("Character" === t?.type && 93 === t.value ? "Empty" : "Unclosed") + " character class");
	}
	function oe(e) {
		return s(e, "Unclosed group");
	}
	function se(e, t, n = null) {
		function r(e, t) {
			for (let n = 0; n < e.length; n++) {
				const r = o(e[n], t, n, e);
				n = Math.max(-1, n + r);
			}
		}
		function o(a, i = null, l = null, c = null) {
			let u = 0, h = !1;
			const p = {
				node: a,
				parent: i,
				key: l,
				container: c,
				root: e,
				remove() {
					ae(c).splice(Math.max(0, ie(l) + u), 1), u--, h = !0;
				},
				removeAllNextSiblings: () => ae(c).splice(ie(l) + 1),
				removeAllPrevSiblings() {
					const e = ie(l) + u;
					return u -= e, ae(c).splice(0, Math.max(0, e));
				},
				replaceWith(e, t = {}) {
					const n = !!t.traverse;
					c ? c[Math.max(0, ie(l) + u)] = e : s(i, "Can't replace root node")[l] = e, n && o(e, i, l, c), h = !0;
				},
				replaceWithMultiple(e, t = {}) {
					const n = !!t.traverse;
					if (ae(c).splice(Math.max(0, ie(l) + u), 1, ...e), u += e.length - 1, n) {
						let t = 0;
						for (let n = 0; n < e.length; n++) t += o(e[n], i, ie(l) + n + t, c);
					}
					h = !0;
				},
				skip() {
					h = !0;
				}
			}, { type: d } = a, g = t["*"], f = t[d], m = "function" == typeof g ? g : g?.enter, y = "function" == typeof f ? f : f?.enter;
			if (m?.(p, n), y?.(p, n), !h) switch (d) {
				case "AbsenceFunction":
				case "CapturingGroup":
				case "Group":
				case "Alternative":
				case "CharacterClass":
				case "LookaroundAssertion":
					r(a.body, a);
					break;
				case "Assertion":
				case "Backreference":
				case "Character":
				case "CharacterSet":
				case "Directive":
				case "Flags":
				case "NamedCallout":
				case "Subroutine": break;
				case "CharacterClassRange":
					o(a.min, a, "min"), o(a.max, a, "max");
					break;
				case "Quantifier":
					o(a.body, a, "body");
					break;
				case "Regex":
					r(a.body, a), o(a.flags, a, "flags");
					break;
				default: throw new Error(`Unexpected node type "${d}"`);
			}
			return f?.exit?.(p, n), g?.exit?.(p, n), u;
		}
		return o(e), e;
	}
	function ae(e) {
		if (!Array.isArray(e)) throw new Error("Container expected");
		return e;
	}
	function ie(e) {
		if ("number" != typeof e) throw new Error("Numeric key expected");
		return e;
	}
	const le = String.raw`\(\?(?:[:=!>A-Za-z\-]|<[=!]|\(DEFINE\))`;
	function ce(e, t) {
		for (let n = 0; n < e.length; n++) e[n] >= t && e[n]++;
	}
	function ue(e, t, n, r) {
		return e.slice(0, t) + r + e.slice(t + n.length);
	}
	const he = Object.freeze({
		DEFAULT: "DEFAULT",
		CHAR_CLASS: "CHAR_CLASS"
	});
	function pe(e, t, n, r) {
		const o = new RegExp(String.raw`${t}|(?<$skip>\[\^?|\\?.)`, "gsu"), s = [!1];
		let a = 0, i = "";
		for (const l of e.matchAll(o)) {
			const { 0: e, groups: { $skip: t } } = l;
			t || r && r === he.DEFAULT != !a ? ("[" === e[0] ? (a++, s.push("^" === e[1])) : "]" === e && a && (a--, s.pop()), i += e) : i += n instanceof Function ? n(l, {
				context: a ? he.CHAR_CLASS : he.DEFAULT,
				negated: s[s.length - 1]
			}) : n;
		}
		return i;
	}
	function de(e, t, n, r) {
		pe(e, t, n, r);
	}
	function ge(e, t, n) {
		return !!function(e, t, n = 0, r) {
			if (!new RegExp(t, "su").test(e)) return null;
			const o = new RegExp(`${t}|(?<$skip>\\\\?.)`, "gsu");
			o.lastIndex = n;
			let s, a = 0;
			for (; s = o.exec(e);) {
				const { 0: e, groups: { $skip: t } } = s;
				if (!(t || r && r === he.DEFAULT != !a)) return s;
				"[" === e ? a++ : "]" === e && a && a--, o.lastIndex == s.index && o.lastIndex++;
			}
			return null;
		}(e, t, 0, n);
	}
	function fe(e, t) {
		const n = /\\?./gsu;
		n.lastIndex = t;
		let r, o = e.length, s = 0, a = 1;
		for (; r = n.exec(e);) {
			const [e] = r;
			if ("[" === e) s++;
			else if (s) "]" === e && s--;
			else if ("(" === e) a++;
			else if (")" === e && (a--, !a)) {
				o = r.index;
				break;
			}
		}
		return e.slice(t, o);
	}
	const me = new RegExp(String.raw`(?<noncapturingStart>${le})|(?<capturingStart>\((?:\?<[^>]+>)?)|\\?.`, "gsu");
	const ye = String.raw`(?:[?*+]|\{\d+(?:,\d*)?\})`, be = new RegExp(String.raw`
\\(?: \d+
  | c[A-Za-z]
  | [gk]<[^>]+>
  | [pPu]\{[^\}]+\}
  | u[A-Fa-f\d]{4}
  | x[A-Fa-f\d]{2}
  )
| \((?: \? (?: [:=!>]
  | <(?:[=!]|[^>]+>)
  | [A-Za-z\-]+:
  | \(DEFINE\)
  ))?
| (?<qBase>${ye})(?<qMod>[?+]?)(?<invalidQ>[?*+\{]?)
| \\?.
`.replace(/\s+/g, ""), "gsu");
	const we = String.raw, ke = we`\(\?R=(?<rDepth>[^\)]+)\)|${we`\\g<(?<gRNameOrNum>[^>&]+)&R=(?<gRDepth>[^>]+)>`}`, _e = we`\(\?<(?![=!])(?<captureName>[^>]+)>`, Ce = we`${_e}|(?<unnamed>\()(?!\?)`, Se = new RegExp(we`${_e}|${ke}|\(\?|\\?.`, "gsu"), ve = "Cannot use multiple overlapping recursions";
	function xe(e) {
		const t = `Max depth must be integer between 2 and 100; used ${e}`;
		if (!/^[1-9]\d*$/.test(e)) throw new Error(t);
		if ((e = +e) < 2 || e > 100) throw new Error(t);
	}
	function Ae(e, t, n, r, o, s, a) {
		const i = /* @__PURE__ */ new Set();
		r && de(e + t, _e, ({ groups: { captureName: e } }) => {
			i.add(e);
		}, he.DEFAULT);
		const l = [
			n,
			r ? i : null,
			o,
			s,
			a
		];
		return `${e}${Ee(`(?:${e}`, "forward", ...l)}(?:)${Ee(`${t})`, "backward", ...l)}${t}`;
	}
	function Ee(e, t, n, r, o, s, a) {
		const i = (e) => "forward" === t ? e + 2 : n - e + 2 - 1;
		let l = "";
		for (let c = 0; c < n; c++) {
			const t = i(c);
			l += pe(e, we`${Ce}|\\k<(?<backref>[^>]+)>`, ({ 0: e, groups: { captureName: n, unnamed: i, backref: l } }) => {
				if (l && r && !r.has(l)) return e;
				const c = `_$${t}`;
				if (i || n) {
					const t = a + s.length + 1;
					return s.push(t), Ne(o, t), i ? e : `(?<${n}${c}>`;
				}
				return we`\k<${l}${c}>`;
			}, he.DEFAULT);
		}
		return l;
	}
	function Ne(e, t) {
		for (let n = 0; n < e.length; n++) e[n] >= t && e[n]++;
	}
	function Ie(e, t, n, r, o, s) {
		if (e.size && r) {
			let a = 0;
			de(t, Ce, () => a++, he.DEFAULT);
			const i = s - a + o, l = /* @__PURE__ */ new Map();
			return e.forEach((e, t) => {
				const o = (r - a * n) / n, s = a * n, c = t > i + a ? t + r : t, u = [];
				for (const l of e) if (l <= i) u.push(l);
				else if (l > i + a + o) u.push(l + r);
				else if (l <= i + a) for (let e = 0; e <= n; e++) u.push(l + a * e);
				else for (let e = 0; e <= n; e++) u.push(l + s + o * e);
				l.set(c, u);
			}), l;
		}
		return e;
	}
	var Pe = String.fromCodePoint, Le = String.raw, $e = {}, Re = globalThis.RegExp;
	function Me(e, { enable: t, disable: n }) {
		return {
			dotAll: !(n?.dotAll || !t?.dotAll && !e.dotAll),
			ignoreCase: !(n?.ignoreCase || !t?.ignoreCase && !e.ignoreCase)
		};
	}
	function Te(e, t, n) {
		return e.has(t) || e.set(t, n), e.get(t);
	}
	function Oe(e, t) {
		return Ge[e] >= Ge[t];
	}
	$e.flagGroups = (() => {
		try {
			new Re("(?i:)");
		} catch {
			return !1;
		}
		return !0;
	})(), $e.unicodeSets = (() => {
		try {
			new Re("[[]]", "v");
		} catch {
			return !1;
		}
		return !0;
	})(), $e.bugFlagVLiteralHyphenIsRange = !!$e.unicodeSets && (() => {
		try {
			new Re(Le`[\d\-a]`, "v");
		} catch {
			return !0;
		}
		return !1;
	})(), $e.bugNestedClassIgnoresNegation = $e.unicodeSets && new Re("[[^a]]", "v").test("a");
	var Ge = {
		ES2025: 2025,
		ES2024: 2024,
		ES2018: 2018
	}, Be = {
		auto: "auto",
		ES2025: "ES2025",
		ES2024: "ES2024",
		ES2018: "ES2018"
	};
	function De(e = {}) {
		if ("[object Object]" !== {}.toString.call(e)) throw new Error("Unexpected options");
		if (void 0 !== e.target && !Be[e.target]) throw new Error(`Unexpected target "${e.target}"`);
		const t = {
			accuracy: "default",
			avoidSubclass: !1,
			flags: "",
			global: !1,
			hasIndices: !1,
			lazyCompileLength: 1 / 0,
			target: "auto",
			verbose: !1,
			...e,
			rules: {
				allowOrphanBackrefs: !1,
				asciiWordBoundaries: !1,
				captureGroup: !1,
				recursionLimit: 20,
				singleline: !1,
				...e.rules
			}
		};
		return "auto" === t.target && (t.target = $e.flagGroups ? "ES2025" : $e.unicodeSets ? "ES2024" : "ES2018"), t;
	}
	var Fe = /* @__PURE__ */ new Set([Pe(304), Pe(305)]), Ue = Le`[\p{L}\p{M}\p{N}\p{Pc}]`;
	function je(e) {
		if (Fe.has(e)) return [e];
		const t = /* @__PURE__ */ new Set(), n = e.toLowerCase(), r = n.toUpperCase(), o = He.get(n), s = ze.get(n), a = qe.get(n);
		return 1 === [...r].length && t.add(r), a && t.add(a), o && t.add(o), t.add(n), s && t.add(s), [...t];
	}
	var We = new Map("C Other\nCc Control cntrl\nCf Format\nCn Unassigned\nCo Private_Use\nCs Surrogate\nL Letter\nLC Cased_Letter\nLl Lowercase_Letter\nLm Modifier_Letter\nLo Other_Letter\nLt Titlecase_Letter\nLu Uppercase_Letter\nM Mark Combining_Mark\nMc Spacing_Mark\nMe Enclosing_Mark\nMn Nonspacing_Mark\nN Number\nNd Decimal_Number digit\nNl Letter_Number\nNo Other_Number\nP Punctuation punct\nPc Connector_Punctuation\nPd Dash_Punctuation\nPe Close_Punctuation\nPf Final_Punctuation\nPi Initial_Punctuation\nPo Other_Punctuation\nPs Open_Punctuation\nS Symbol\nSc Currency_Symbol\nSk Modifier_Symbol\nSm Math_Symbol\nSo Other_Symbol\nZ Separator\nZl Line_Separator\nZp Paragraph_Separator\nZs Space_Separator\nASCII\nASCII_Hex_Digit AHex\nAlphabetic Alpha\nAny\nAssigned\nBidi_Control Bidi_C\nBidi_Mirrored Bidi_M\nCase_Ignorable CI\nCased\nChanges_When_Casefolded CWCF\nChanges_When_Casemapped CWCM\nChanges_When_Lowercased CWL\nChanges_When_NFKC_Casefolded CWKCF\nChanges_When_Titlecased CWT\nChanges_When_Uppercased CWU\nDash\nDefault_Ignorable_Code_Point DI\nDeprecated Dep\nDiacritic Dia\nEmoji\nEmoji_Component EComp\nEmoji_Modifier EMod\nEmoji_Modifier_Base EBase\nEmoji_Presentation EPres\nExtended_Pictographic ExtPict\nExtender Ext\nGrapheme_Base Gr_Base\nGrapheme_Extend Gr_Ext\nHex_Digit Hex\nIDS_Binary_Operator IDSB\nIDS_Trinary_Operator IDST\nID_Continue IDC\nID_Start IDS\nIdeographic Ideo\nJoin_Control Join_C\nLogical_Order_Exception LOE\nLowercase Lower\nMath\nNoncharacter_Code_Point NChar\nPattern_Syntax Pat_Syn\nPattern_White_Space Pat_WS\nQuotation_Mark QMark\nRadical\nRegional_Indicator RI\nSentence_Terminal STerm\nSoft_Dotted SD\nTerminal_Punctuation Term\nUnified_Ideograph UIdeo\nUppercase Upper\nVariation_Selector VS\nWhite_Space space\nXID_Continue XIDC\nXID_Start XIDS".split(/\s/).map((e) => [ne(e), e])), ze = /* @__PURE__ */ new Map([["s", Pe(383)], [Pe(383), "s"]]), qe = /* @__PURE__ */ new Map([
		[Pe(223), Pe(7838)],
		[Pe(107), Pe(8490)],
		[Pe(229), Pe(8491)],
		[Pe(969), Pe(8486)]
	]), He = new Map([
		Xe(453),
		Xe(456),
		Xe(459),
		Xe(498),
		...Ke(8072, 8079),
		...Ke(8088, 8095),
		...Ke(8104, 8111),
		Xe(8124),
		Xe(8140),
		Xe(8188)
	]), Ve = /* @__PURE__ */ new Map([
		["alnum", Le`[\p{Alpha}\p{Nd}]`],
		["alpha", Le`\p{Alpha}`],
		["ascii", Le`\p{ASCII}`],
		["blank", Le`[\p{Zs}\t]`],
		["cntrl", Le`\p{Cc}`],
		["digit", Le`\p{Nd}`],
		["graph", Le`[\P{space}&&\P{Cc}&&\P{Cn}&&\P{Cs}]`],
		["lower", Le`\p{Lower}`],
		["print", Le`[[\P{space}&&\P{Cc}&&\P{Cn}&&\P{Cs}]\p{Zs}]`],
		["punct", Le`[\p{P}\p{S}]`],
		["space", Le`\p{space}`],
		["upper", Le`\p{Upper}`],
		["word", Le`[\p{Alpha}\p{M}\p{Nd}\p{Pc}]`],
		["xdigit", Le`\p{AHex}`]
	]);
	function Xe(e) {
		const t = Pe(e);
		return [t.toLowerCase(), t];
	}
	function Ke(e, t) {
		return function(e, t) {
			const n = [];
			for (let r = e; r <= t; r++) n.push(r);
			return n;
		}(e, t).map((e) => Xe(e));
	}
	var Ze = /* @__PURE__ */ new Set([
		"Lower",
		"Lowercase",
		"Upper",
		"Uppercase",
		"Ll",
		"Lowercase_Letter",
		"Lt",
		"Titlecase_Letter",
		"Lu",
		"Uppercase_Letter"
	]);
	var Qe = {
		AbsenceFunction({ node: e, parent: t, replaceWith: n }) {
			const { body: r, kind: o } = e;
			if ("repeater" !== o) throw new Error("Unsupported absence function \"(?~|\"");
			{
				const e = V();
				e.body[0].body.push(X({
					negate: !0,
					body: r
				}), Q("Any"));
				const o = V();
				o.body[0].body.push(K("greedy", 0, 1 / 0, e)), n(dt(o, t), { traverse: !0 });
			}
		},
		Alternative: {
			enter({ node: e, parent: t, key: n }, { flagDirectivesByAlt: r }) {
				const o = e.body.filter((e) => "flags" === e.kind);
				for (let s = n + 1; s < t.body.length; s++) Te(r, t.body[s], []).push(...o);
			},
			exit({ node: e }, { flagDirectivesByAlt: t }) {
				if (t.get(e)?.length) {
					const n = ot(t.get(e));
					if (n) {
						const t = V({ flags: n });
						t.body[0].body = e.body, e.body = [dt(t, e)];
					}
				}
			}
		},
		Assertion({ node: e, parent: t, key: n, container: r, root: o, remove: s, replaceWith: a }, i) {
			const { kind: l, negate: c } = e, { asciiWordBoundaries: u, avoidSubclass: h, supportedGNodes: p, wordIsAscii: d } = i;
			if ("text_segment_boundary" === l) throw new Error(`Unsupported text segment boundary "\\${c ? "Y" : "y"}"`);
			if ("line_end" === l) a(dt(X({ body: [D({ body: [F("string_end")] }), D({ body: [W(10)] })] }), t));
			else if ("line_start" === l) a(dt(ut(Le`(?<=\A|\n(?!\z))`, { skipLookbehindValidation: !0 }), t));
			else if ("search_start" === l) if (p.has(e)) o.flags.sticky = !0, s();
			else {
				const e = r[n - 1];
				if (e && function(e) {
					const t = [
						"Character",
						"CharacterClass",
						"CharacterSet"
					];
					return t.includes(e.type) || "Quantifier" === e.type && e.min && t.includes(e.body.type);
				}(e)) a(dt(X({ negate: !0 }), t));
				else {
					if (h) throw new Error(Le`Uses "\G" in a way that requires a subclass`);
					a(pt(F("string_start"), t)), i.strategy = "clip_search";
				}
			}
			else if ("string_end" === l || "string_start" === l);
			else if ("string_end_newline" === l) a(dt(ut(Le`(?=\n?\z)`), t));
			else {
				if ("word_boundary" !== l) throw new Error(`Unexpected assertion kind "${l}"`);
				if (!d && !u) a(dt(ut(c ? `(?:(?<=${Ue})(?=${Ue})|(?<!${Ue})(?!${Ue}))` : `(?:(?<=${Ue})(?!${Ue})|(?<!${Ue})(?=${Ue}))`), t));
			}
		},
		Backreference({ node: e }, { jsGroupNameMap: t }) {
			let { ref: n } = e;
			"string" != typeof n || ct(n) || (n = rt(n, t), e.ref = n);
		},
		CapturingGroup({ node: e }, { jsGroupNameMap: t, subroutineRefMap: n }) {
			let { name: r } = e;
			r && !ct(r) && (r = rt(r, t), e.name = r), n.set(e.number, e), r && n.set(r, e);
		},
		CharacterClassRange({ node: e, parent: t, replaceWith: n }) {
			"intersection" === t.kind && n(dt(z({ body: [e] }), t), { traverse: !0 });
		},
		CharacterSet({ node: e, parent: t, replaceWith: n }, { accuracy: r, minTargetEs2024: o, digitIsAscii: s, spaceIsAscii: a, wordIsAscii: i }) {
			const { kind: l, negate: c, value: u } = e;
			if (!s || "digit" !== l && "digit" !== u) if (!a || "space" !== l && "space" !== u) if (!i || "word" !== l && "word" !== u) if ("any" === l) n(pt(Q("Any"), t));
			else if ("digit" === l) n(pt(Q("Nd", { negate: c }), t));
			else if ("dot" === l);
			else if ("text_segment" === l) {
				if ("strict" === r) throw new Error(Le`Use of "\X" requires non-strict accuracy`);
				const e = "\\p{Emoji}(?:\\p{EMod}|\\uFE0F\\u20E3?|[\\x{E0020}-\\x{E007E}]+\\x{E007F})?", s = Le`\p{RI}{2}|${e}(?:\u200D${e})*`;
				n(dt(ut(Le`(?>\r\n|${o ? Le`\p{RGI_Emoji}` : s}|\P{M}\p{M}*)`, { skipPropertyNameValidation: !0 }), t));
			} else if ("hex" === l) n(pt(Q("AHex", { negate: c }), t));
			else if ("newline" === l) n(dt(ut(c ? "[^\n]" : "(?>\r\n?|[\n\v\f\u2028\u2029])"), t));
			else if ("posix" === l) if (o || "graph" !== u && "print" !== u) n(dt(ht(ut(Ve.get(u)), c), t));
			else {
				if ("strict" === r) throw new Error(`POSIX class "${u}" requires min target ES2024 or non-strict accuracy`);
				let e = {
					graph: "!-~",
					print: " -~"
				}[u];
				c && (e = `\0-${Pe(e.codePointAt(0) - 1)}${Pe(e.codePointAt(2) + 1)}-􏿿`), n(dt(ut(`[${e}]`), t));
			}
			else if ("property" === l) We.has(ne(u)) || (e.key = "sc");
			else if ("space" === l) n(pt(Q("space", { negate: c }), t));
			else {
				if ("word" !== l) throw new Error(`Unexpected character set kind "${l}"`);
				n(dt(ht(ut(Ue), c), t));
			}
			else n(pt(q("word", { negate: c }), t));
			else n(dt(ht(ut("[	-\r ]"), c), t));
			else n(pt(q("digit", { negate: c }), t));
		},
		Directive({ node: e, parent: t, root: n, remove: r, replaceWith: o, removeAllPrevSiblings: s, removeAllNextSiblings: a }) {
			const { kind: i, flags: l } = e;
			if ("flags" === i) if (l.enable || l.disable) {
				const e = V({ flags: l });
				e.body[0].body = a(), o(dt(e, t), { traverse: !0 });
			} else r();
			else {
				if ("keep" !== i) throw new Error(`Unexpected directive kind "${i}"`);
				{
					const e = n.body[0], r = 1 === n.body.length && R(e, { type: "Group" }) && 1 === e.body[0].body.length ? e.body[0] : n;
					if (t.parent !== r || r.body.length > 1) throw new Error(Le`Uses "\K" in a way that's unsupported`);
					const a = X({ behind: !0 });
					a.body[0].body = s(), o(dt(a, t));
				}
			}
		},
		Flags({ node: e, parent: t }) {
			if (e.posixIsAscii) throw new Error("Unsupported flag \"P\"");
			if ("word" === e.textSegmentMode) throw new Error("Unsupported flag \"y{w}\"");
			[
				"digitIsAscii",
				"extended",
				"posixIsAscii",
				"spaceIsAscii",
				"wordIsAscii",
				"textSegmentMode"
			].forEach((t) => delete e[t]), Object.assign(e, {
				global: !1,
				hasIndices: !1,
				multiline: !1,
				sticky: e.sticky ?? !1
			}), t.options = {
				disable: {
					x: !0,
					n: !0
				},
				force: { v: !0 }
			};
		},
		Group({ node: e }) {
			if (!e.flags) return;
			const { enable: t, disable: n } = e.flags;
			t?.extended && delete t.extended, n?.extended && delete n.extended, t?.dotAll && n?.dotAll && delete t.dotAll, t?.ignoreCase && n?.ignoreCase && delete t.ignoreCase, t && !Object.keys(t).length && delete e.flags.enable, n && !Object.keys(n).length && delete e.flags.disable, !e.flags.enable && !e.flags.disable && delete e.flags;
		},
		LookaroundAssertion({ node: e }, t) {
			const { kind: n } = e;
			"lookbehind" === n && (t.passedLookbehind = !0);
		},
		NamedCallout({ node: e, parent: t, replaceWith: n }) {
			const { kind: r } = e;
			if ("fail" !== r) throw new Error(`Unsupported named callout "(*${r.toUpperCase()}"`);
			n(dt(X({ negate: !0 }), t));
		},
		Quantifier({ node: e }) {
			if ("Quantifier" === e.body.type) {
				const t = V();
				t.body[0].body.push(e.body), e.body = dt(t, e);
			}
		},
		Regex: {
			enter({ node: e }, { supportedGNodes: t }) {
				const n = [];
				let r = !1, o = !1;
				for (const s of e.body) if (1 === s.body.length && "search_start" === s.body[0].kind) s.body.pop();
				else {
					const e = it(s.body);
					e ? (r = !0, Array.isArray(e) ? n.push(...e) : n.push(e)) : o = !0;
				}
				r && !o && n.forEach((e) => t.add(e));
			},
			exit(e, { accuracy: t, passedLookbehind: n, strategy: r }) {
				if ("strict" === t && n && r) throw new Error(Le`Uses "\G" in a way that requires non-strict accuracy`);
			}
		},
		Subroutine({ node: e }, { jsGroupNameMap: t }) {
			let { ref: n } = e;
			"string" != typeof n || ct(n) || (n = rt(n, t), e.ref = n);
		}
	}, Ye = {
		Backreference({ node: e }, { multiplexCapturesToLeftByRef: t, reffedNodesByReferencer: n }) {
			const { orphan: r, ref: o } = e;
			r || n.set(e, [...t.get(o).map(({ node: e }) => e)]);
		},
		CapturingGroup: {
			enter({ node: e, parent: t, replaceWith: n, skip: r }, { groupOriginByCopy: o, groupsByName: s, multiplexCapturesToLeftByRef: a, openRefs: i, reffedNodesByReferencer: l }) {
				const c = o.get(e);
				if (c && i.has(e.number)) {
					const r = pt(nt(e.number), t);
					l.set(r, i.get(e.number)), n(r);
					return;
				}
				i.set(e.number, e), a.set(e.number, []), e.name && Te(a, e.name, []);
				const u = a.get(e.name ?? e.number);
				for (let h = 0; h < u.length; h++) {
					const t = u[h];
					if (c === t.node || c && c === t.origin || e === t.origin) {
						u.splice(h, 1);
						break;
					}
				}
				if (a.get(e.number).push({
					node: e,
					origin: c
				}), e.name && a.get(e.name).push({
					node: e,
					origin: c
				}), e.name) {
					const t = Te(s, e.name, /* @__PURE__ */ new Map());
					let n = !1;
					if (c) n = !0;
					else for (const e of t.values()) if (!e.hasDuplicateNameToRemove) {
						n = !0;
						break;
					}
					s.get(e.name).set(e, {
						node: e,
						hasDuplicateNameToRemove: n
					});
				}
			},
			exit({ node: e }, { openRefs: t }) {
				t.delete(e.number);
			}
		},
		Group: {
			enter({ node: e }, t) {
				t.prevFlags = t.currentFlags, e.flags && (t.currentFlags = Me(t.currentFlags, e.flags));
			},
			exit(e, t) {
				t.currentFlags = t.prevFlags;
			}
		},
		Subroutine({ node: e, parent: t, replaceWith: n }, r) {
			const { isRecursive: o, ref: s } = e;
			if (o) {
				let n = t;
				for (; (n = n.parent) && ("CapturingGroup" !== n.type || n.name !== s && n.number !== s););
				r.reffedNodesByReferencer.set(e, n);
				return;
			}
			const a = r.subroutineRefMap.get(s), i = 0 === s, l = i ? nt(0) : tt(a, r.groupOriginByCopy, null);
			let c = l;
			if (!i) {
				const e = ot(function(e, t) {
					const n = [];
					for (; e = e.parent;) t && !t(e) || n.push(e);
					return n;
				}(a, (e) => "Group" === e.type && !!e.flags)), t = e ? Me(r.globalFlags, e) : r.globalFlags;
				(function(e, t) {
					return e.dotAll === t.dotAll && e.ignoreCase === t.ignoreCase;
				})(t, r.currentFlags) || (c = V({ flags: st(t) }), c.body[0].body.push(l));
			}
			n(dt(c, t), { traverse: !i });
		}
	}, Je = {
		Backreference({ node: e, parent: t, replaceWith: n }, r) {
			if (e.orphan) return void (r.highestOrphanBackref = Math.max(r.highestOrphanBackref, e.ref));
			const o = r.reffedNodesByReferencer.get(e).filter((t) => function(e, t) {
				let n = t;
				do {
					if ("Regex" === n.type) return !1;
					if ("Alternative" === n.type) continue;
					if (n === e) return !1;
					const t = at(n.parent);
					for (const r of t) {
						if (r === n) break;
						if (r === e || lt(r, e)) return !0;
					}
				} while (n = n.parent);
				throw new Error("Unexpected path");
			}(t, e));
			o.length ? o.length > 1 ? n(dt(V({
				atomic: !0,
				body: o.reverse().map((e) => D({ body: [U(e.number)] }))
			}), t)) : e.ref = o[0].number : n(dt(X({ negate: !0 }), t));
		},
		CapturingGroup({ node: e }, t) {
			e.number = ++t.numCapturesToLeft, e.name && t.groupsByName.get(e.name).get(e).hasDuplicateNameToRemove && delete e.name;
		},
		Regex: { exit({ node: e }, t) {
			const n = Math.max(t.highestOrphanBackref - t.numCapturesToLeft, 0);
			for (let r = 0; r < n; r++) {
				const t = j();
				e.body.at(-1).body.push(t);
			}
		} },
		Subroutine({ node: e }, t) {
			e.isRecursive && 0 !== e.ref && (e.ref = t.reffedNodesByReferencer.get(e).number);
		}
	};
	function et(e) {
		se(e, { "*"({ node: e, parent: t }) {
			e.parent = t;
		} });
	}
	function tt(e, t, n, r) {
		const o = Array.isArray(e) ? [] : {};
		for (const [s, a] of Object.entries(e)) "parent" === s ? o.parent = Array.isArray(n) ? r : n : a && "object" == typeof a ? o[s] = tt(a, t, o, n) : ("type" === s && "CapturingGroup" === a && t.set(o, t.get(e) ?? e), o[s] = a);
		return o;
	}
	function nt(e) {
		const t = Z(e);
		return t.isRecursive = !0, t;
	}
	function rt(e, t) {
		if (t.has(e)) return t.get(e);
		const n = `$${t.size}_${e.replace(/^[^$_\p{IDS}]|[^$\u200C\u200D\p{IDC}]/gu, "_")}`;
		return t.set(e, n), n;
	}
	function ot(e) {
		const t = ["dotAll", "ignoreCase"], n = {
			enable: {},
			disable: {}
		};
		return e.forEach(({ flags: e }) => {
			t.forEach((t) => {
				e.enable?.[t] && (delete n.disable[t], n.enable[t] = !0), e.disable?.[t] && (n.disable[t] = !0);
			});
		}), Object.keys(n.enable).length || delete n.enable, Object.keys(n.disable).length || delete n.disable, n.enable || n.disable ? n : null;
	}
	function st({ dotAll: e, ignoreCase: t }) {
		const n = {};
		return (e || t) && (n.enable = {}, e && (n.enable.dotAll = !0), t && (n.enable.ignoreCase = !0)), e && t || (n.disable = {}, !e && (n.disable.dotAll = !0), !t && (n.disable.ignoreCase = !0)), n;
	}
	function at(e) {
		if (!e) throw new Error("Node expected");
		const { body: t } = e;
		return Array.isArray(t) ? t : t ? [t] : null;
	}
	function it(e) {
		const t = e.find((e) => "search_start" === e.kind || function(e, t) {
			const n = {
				negate: null,
				...t
			};
			return "LookaroundAssertion" === e.type && (null === n.negate || e.negate === n.negate) && 1 === e.body.length && R(e.body[0], {
				type: "Assertion",
				kind: "search_start"
			});
		}(e, { negate: !1 }) || !function({ type: e }) {
			return "Assertion" === e || "Directive" === e || "LookaroundAssertion" === e;
		}(e));
		if (!t) return null;
		if ("search_start" === t.kind) return t;
		if ("LookaroundAssertion" === t.type) return t.body[0].body[0];
		if ("CapturingGroup" === t.type || "Group" === t.type) {
			const e = [];
			for (const n of t.body) {
				const t = it(n.body);
				if (!t) return null;
				Array.isArray(t) ? e.push(...t) : e.push(t);
			}
			return e;
		}
		return null;
	}
	function lt(e, t) {
		const n = at(e) ?? [];
		for (const r of n) if (r === t || lt(r, t)) return !0;
		return !1;
	}
	function ct(e) {
		return /^[$_\p{IDS}][$\u200C\u200D\p{IDC}]*$/u.test(e);
	}
	function ut(e, t) {
		const n = T(e, {
			...t,
			unicodePropertyMap: We
		}).body;
		return n.length > 1 || n[0].body.length > 1 ? V({ body: n }) : n[0].body[0];
	}
	function ht(e, t) {
		return e.negate = t, e;
	}
	function pt(e, t) {
		return e.parent = t, e;
	}
	function dt(e, t) {
		return et(e), e.parent = t, e;
	}
	function gt(e, t) {
		const n = De(t), r = Oe(n.target, "ES2024"), o = Oe(n.target, "ES2025"), s = n.rules.recursionLimit;
		if (!Number.isInteger(s) || s < 2 || s > 20) throw new Error("Invalid recursionLimit; use 2-20");
		let a = null, i = null;
		if (!o) {
			const t = [e.flags.ignoreCase];
			se(e, ft, {
				getCurrentModI: () => t.at(-1),
				popModI() {
					t.pop();
				},
				pushModI(e) {
					t.push(e);
				},
				setHasCasedChar() {
					t.at(-1) ? a = !0 : i = !0;
				}
			});
		}
		const l = {
			dotAll: e.flags.dotAll,
			ignoreCase: !(!e.flags.ignoreCase && !a || i)
		};
		let c = e;
		const u = {
			accuracy: n.accuracy,
			appliedGlobalFlags: l,
			captureMap: /* @__PURE__ */ new Map(),
			currentFlags: {
				dotAll: e.flags.dotAll,
				ignoreCase: e.flags.ignoreCase
			},
			inCharClass: !1,
			lastNode: c,
			originMap: e._originMap,
			recursionLimit: s,
			useAppliedIgnoreCase: !(o || !a || !i),
			useFlagMods: o,
			useFlagV: r,
			verbose: n.verbose
		};
		function h(e) {
			return u.lastNode = c, c = e, function(e, t) {
				if (null == e) throw new Error(t ?? "Value expected");
				return e;
			}(mt[e.type], `Unexpected node type "${e.type}"`)(e, u, h);
		}
		const p = {
			pattern: e.body.map(h).join("|"),
			flags: h(e.flags),
			options: { ...e.options }
		};
		return r || (delete p.options.force.v, p.options.disable.v = !0, p.options.unicodeSetsPlugin = null), p._captureTransfers = /* @__PURE__ */ new Map(), p._hiddenCaptures = [], u.captureMap.forEach((e, t) => {
			e.hidden && p._hiddenCaptures.push(t), e.transferTo && Te(p._captureTransfers, e.transferTo, []).push(t);
		}), p;
	}
	var ft = {
		"*": {
			enter({ node: e }, t) {
				if (xt(e)) {
					const n = t.getCurrentModI();
					t.pushModI(e.flags ? Me({ ignoreCase: n }, e.flags).ignoreCase : n);
				}
			},
			exit({ node: e }, t) {
				xt(e) && t.popModI();
			}
		},
		Backreference(e, t) {
			t.setHasCasedChar();
		},
		Character({ node: e }, t) {
			Ct(Pe(e.value)) && t.setHasCasedChar();
		},
		CharacterClassRange({ node: e, skip: t }, n) {
			t(), St(e, { firstOnly: !0 }).length && n.setHasCasedChar();
		},
		CharacterSet({ node: e }, t) {
			"property" === e.kind && Ze.has(e.value) && t.setHasCasedChar();
		}
	}, mt = {
		Alternative: ({ body: e }, t, n) => e.map(n).join(""),
		Assertion({ kind: e, negate: t }) {
			if ("string_end" === e) return "$";
			if ("string_start" === e) return "^";
			if ("word_boundary" === e) return t ? Le`\B` : Le`\b`;
			throw new Error(`Unexpected assertion kind "${e}"`);
		},
		Backreference({ ref: e }, t) {
			if ("number" != typeof e) throw new Error("Unexpected named backref in transformed AST");
			if (!t.useFlagMods && "strict" === t.accuracy && t.currentFlags.ignoreCase && !t.captureMap.get(e).ignoreCase) throw new Error("Use of case-insensitive backref to case-sensitive group requires target ES2025 or non-strict accuracy");
			return "\\" + e;
		},
		CapturingGroup(e, t, n) {
			const { body: r, name: o, number: s } = e, a = { ignoreCase: t.currentFlags.ignoreCase }, i = t.originMap.get(e);
			return i && (a.hidden = !0, s > i.number && (a.transferTo = i.number)), t.captureMap.set(s, a), `(${o ? `?<${o}>` : ""}${r.map(n).join("|")})`;
		},
		Character({ value: e }, t) {
			const n = Pe(e), r = vt(e, {
				escDigit: "Backreference" === t.lastNode.type,
				inCharClass: t.inCharClass,
				useFlagV: t.useFlagV
			});
			if (r !== n) return r;
			if (t.useAppliedIgnoreCase && t.currentFlags.ignoreCase && Ct(n)) {
				const e = je(n);
				return t.inCharClass ? e.join("") : e.length > 1 ? `[${e.join("")}]` : e[0];
			}
			return n;
		},
		CharacterClass(e, t, n) {
			const { kind: r, negate: o, parent: s } = e;
			let { body: a } = e;
			if ("intersection" === r && !t.useFlagV) throw new Error("Use of character class intersection requires min target ES2024");
			$e.bugFlagVLiteralHyphenIsRange && t.useFlagV && a.some(At) && (a = [W(45), ...a.filter((e) => !At(e))]);
			const i = () => `[${o ? "^" : ""}${a.map(n).join("intersection" === r ? "&&" : "")}]`;
			if (!t.inCharClass) {
				if ((!t.useFlagV || $e.bugNestedClassIgnoresNegation) && !o) {
					const t = a.filter((e) => "CharacterClass" === e.type && "union" === e.kind && e.negate);
					if (t.length) {
						const r = V(), o = r.body[0];
						return r.parent = s, o.parent = r, a = a.filter((e) => !t.includes(e)), e.body = a, a.length ? (e.parent = o, o.body.push(e)) : r.body.pop(), t.forEach((e) => {
							const t = D({ body: [e] });
							e.parent = t, t.parent = r, r.body.push(t);
						}), n(r);
					}
				}
				t.inCharClass = !0;
				const r = i();
				return t.inCharClass = !1, r;
			}
			const l = a[0];
			if ("union" === r && !o && l && ((!t.useFlagV || !t.verbose) && "union" === s.kind && (!$e.bugFlagVLiteralHyphenIsRange || !t.useFlagV) || !t.verbose && "intersection" === s.kind && 1 === a.length && "CharacterClassRange" !== l.type)) return a.map(n).join("");
			if (!t.useFlagV && "CharacterClass" === s.type) throw new Error("Uses nested character class in a way that requires min target ES2024");
			return i();
		},
		CharacterClassRange(e, t) {
			const n = e.min.value, r = e.max.value, o = {
				escDigit: !1,
				inCharClass: !0,
				useFlagV: t.useFlagV
			}, s = vt(n, o), a = vt(r, o), i = /* @__PURE__ */ new Set();
			return t.useAppliedIgnoreCase && t.currentFlags.ignoreCase && function(e) {
				const t = e.map((e) => e.codePointAt(0)).sort((e, t) => e - t), n = [];
				let r = null;
				for (let o = 0; o < t.length; o++) t[o + 1] === t[o] + 1 ? r ??= t[o] : null === r ? n.push(t[o]) : (n.push([r, t[o]]), r = null);
				return n;
			}(St(e)).forEach((e) => {
				i.add(Array.isArray(e) ? `${vt(e[0], o)}-${vt(e[1], o)}` : vt(e, o));
			}), `${s}-${a}${[...i].join("")}`;
		},
		CharacterSet({ kind: e, negate: t, value: n, key: r }, o) {
			if ("dot" === e) return o.currentFlags.dotAll ? o.appliedGlobalFlags.dotAll || o.useFlagMods ? "." : "[^]" : Le`[^\n]`;
			if ("digit" === e) return t ? Le`\D` : Le`\d`;
			if ("property" === e) {
				if (o.useAppliedIgnoreCase && o.currentFlags.ignoreCase && Ze.has(n)) throw new Error(`Unicode property "${n}" can't be case-insensitive when other chars have specific case`);
				return `${t ? Le`\P` : Le`\p`}{${r ? `${r}=` : ""}${n}}`;
			}
			if ("word" === e) return t ? Le`\W` : Le`\w`;
			throw new Error(`Unexpected character set kind "${e}"`);
		},
		Flags: (e, t) => (t.appliedGlobalFlags.ignoreCase ? "i" : "") + (e.dotAll ? "s" : "") + (e.sticky ? "y" : ""),
		Group({ atomic: e, body: t, flags: n, parent: r }, o, s) {
			const a = o.currentFlags;
			n && (o.currentFlags = Me(a, n));
			const i = t.map(s).join("|"), l = o.verbose || 1 !== t.length || "Quantifier" === r.type || e || o.useFlagMods && n ? `(?${function(e, t, n) {
				if (e) return ">";
				let r = "";
				if (t && n) {
					const { enable: e, disable: n } = t;
					r = (e?.ignoreCase ? "i" : "") + (e?.dotAll ? "s" : "") + (n ? "-" : "") + (n?.ignoreCase ? "i" : "") + (n?.dotAll ? "s" : "");
				}
				return `${r}:`;
			}(e, n, o.useFlagMods)}${i})` : i;
			return o.currentFlags = a, l;
		},
		LookaroundAssertion: ({ body: e, kind: t, negate: n }, r, o) => `(?${"lookahead" === t ? "" : "<"}${n ? "!" : "="}${e.map(o).join("|")})`,
		Quantifier: (e, t, n) => n(e.body) + function({ kind: e, max: t, min: n }) {
			let r;
			r = n || 1 !== t ? n || t !== 1 / 0 ? 1 === n && t === 1 / 0 ? "+" : n === t ? `{${n}}` : `{${n},${t === 1 / 0 ? "" : t}}` : "*" : "?";
			return r + {
				greedy: "",
				lazy: "?",
				possessive: "+"
			}[e];
		}(e),
		Subroutine({ isRecursive: e, ref: t }, n) {
			if (!e) throw new Error("Unexpected non-recursive subroutine in transformed AST");
			const r = n.recursionLimit;
			return 0 === t ? `(?R=${r})` : Le`\g<${t}&R=${r}>`;
		}
	}, yt = /* @__PURE__ */ new Set([
		"$",
		"(",
		")",
		"*",
		"+",
		".",
		"?",
		"[",
		"\\",
		"]",
		"^",
		"{",
		"|",
		"}"
	]), bt = /* @__PURE__ */ new Set([
		"-",
		"\\",
		"]",
		"^",
		"["
	]), wt = /* @__PURE__ */ new Set([
		"(",
		")",
		"-",
		"/",
		"[",
		"\\",
		"]",
		"^",
		"{",
		"|",
		"}",
		"!",
		"#",
		"$",
		"%",
		"&",
		"*",
		"+",
		",",
		".",
		":",
		";",
		"<",
		"=",
		">",
		"?",
		"@",
		"`",
		"~"
	]), kt = /* @__PURE__ */ new Map([
		[9, Le`\t`],
		[10, Le`\n`],
		[11, Le`\v`],
		[12, Le`\f`],
		[13, Le`\r`],
		[8232, Le`\u2028`],
		[8233, Le`\u2029`],
		[65279, Le`\uFEFF`]
	]), _t = /^\p{Cased}$/u;
	function Ct(e) {
		return _t.test(e);
	}
	function St(e, t) {
		const n = !!t?.firstOnly, r = e.min.value, o = e.max.value, s = [];
		if (r < 65 && (65535 === o || o >= 131071) || 65536 === r && o >= 131071) return s;
		for (let a = r; a <= o; a++) {
			const e = Pe(a);
			if (!Ct(e)) continue;
			const t = je(e).filter((e) => {
				const t = e.codePointAt(0);
				return t < r || t > o;
			});
			if (t.length && (s.push(...t), n)) break;
		}
		return s;
	}
	function vt(e, { escDigit: t, inCharClass: n, useFlagV: r }) {
		if (kt.has(e)) return kt.get(e);
		if (e < 32 || e > 126 && e < 160 || e > 262143 || t && (o = e) > 47 && o < 58) return e > 255 ? `\\u{${e.toString(16).toUpperCase()}}` : `\\x${e.toString(16).toUpperCase().padStart(2, "0")}`;
		var o;
		const s = n ? r ? wt : bt : yt, a = Pe(e);
		return (s.has(a) ? "\\" : "") + a;
	}
	function xt({ type: e }) {
		return "CapturingGroup" === e || "Group" === e || "LookaroundAssertion" === e;
	}
	function At({ type: e, value: t }) {
		return "Character" === e && 45 === t;
	}
	var Et = class e extends RegExp {
		#e = /* @__PURE__ */ new Map();
		#t = null;
		#n;
		#r = null;
		#o = null;
		rawOptions = {};
		get source() {
			return this.#n || "(?:)";
		}
		constructor(t, n, r) {
			const o = !!r?.lazyCompile;
			if (t instanceof RegExp) {
				if (r) throw new Error("Cannot provide options when copying a regexp");
				const o = t;
				super(o, n), this.#n = o.source, o instanceof e && (this.#e = o.#e, this.#r = o.#r, this.#o = o.#o, this.rawOptions = o.rawOptions);
			} else {
				const e = {
					hiddenCaptures: [],
					strategy: null,
					transfers: [],
					...r
				};
				super(o ? "" : t, n), this.#n = t, this.#e = function(e, t) {
					const n = /* @__PURE__ */ new Map();
					for (const r of e) n.set(r, { hidden: !0 });
					for (const [r, o] of t) for (const e of o) Te(n, e, {}).transferTo = r;
					return n;
				}(e.hiddenCaptures, e.transfers), this.#o = e.strategy, this.rawOptions = r ?? {};
			}
			o || (this.#t = this);
		}
		exec(t) {
			if (!this.#t) {
				const { lazyCompile: t, ...n } = this.rawOptions;
				this.#t = new e(this.#n, this.flags, n);
			}
			const n = this.global || this.sticky, r = this.lastIndex;
			if ("clip_search" === this.#o && n && r) {
				this.lastIndex = 0;
				const e = this.#s(t.slice(r));
				return e && (function(e, t, n, r) {
					if (e.index += t, e.input = n, r) {
						const n = e.indices;
						for (let e = 0; e < n.length; e++) {
							const r = n[e];
							r && (n[e] = [r[0] + t, r[1] + t]);
						}
						const r = n.groups;
						r && Object.keys(r).forEach((e) => {
							const n = r[e];
							n && (r[e] = [n[0] + t, n[1] + t]);
						});
					}
				}(e, r, t, this.hasIndices), this.lastIndex += r), e;
			}
			return this.#s(t);
		}
		#s(e) {
			this.#t.lastIndex = this.lastIndex;
			const t = super.exec.call(this.#t, e);
			if (this.lastIndex = this.#t.lastIndex, !t || !this.#e.size) return t;
			const n = [...t];
			let r;
			t.length = 1, this.hasIndices && (r = [...t.indices], t.indices.length = 1);
			const o = [0];
			for (let s = 1; s < n.length; s++) {
				const { hidden: e, transferTo: a } = this.#e.get(s) ?? {};
				if (e ? o.push(null) : (o.push(t.length), t.push(n[s]), this.hasIndices && t.indices.push(r[s])), a && void 0 !== n[s]) {
					const e = o[a];
					if (!e) throw new Error(`Invalid capture transfer to "${e}"`);
					if (t[e] = n[s], this.hasIndices && (t.indices[e] = r[s]), t.groups) {
						this.#r || (this.#r = Nt(this.source));
						const e = this.#r.get(a);
						e && (t.groups[e] = n[s], this.hasIndices && (t.indices.groups[e] = r[s]));
					}
				}
			}
			return t;
		}
	};
	function Nt(e) {
		const t = /(?<capture>\((?:\?<(?![=!])(?<name>[^>]+)>|(?!\?)))|\\?./gsu, n = /* @__PURE__ */ new Map();
		let r, o = 0, s = 0;
		for (; r = t.exec(e);) {
			const { 0: e, groups: { capture: t, name: a } } = r;
			"[" === e ? o++ : o ? "]" === e && o-- : t && (s++, a && n.set(s, a));
		}
		return n;
	}
	function It(e, t) {
		const n = function(e, t) {
			const n = De(t), r = function(e, t) {
				const n = {
					accuracy: "default",
					asciiWordBoundaries: !1,
					avoidSubclass: !1,
					bestEffortTarget: "ES2025",
					...t
				};
				et(e);
				const r = {
					accuracy: n.accuracy,
					asciiWordBoundaries: n.asciiWordBoundaries,
					avoidSubclass: n.avoidSubclass,
					flagDirectivesByAlt: /* @__PURE__ */ new Map(),
					jsGroupNameMap: /* @__PURE__ */ new Map(),
					minTargetEs2024: Oe(n.bestEffortTarget, "ES2024"),
					passedLookbehind: !1,
					strategy: null,
					subroutineRefMap: /* @__PURE__ */ new Map(),
					supportedGNodes: /* @__PURE__ */ new Set(),
					digitIsAscii: e.flags.digitIsAscii,
					spaceIsAscii: e.flags.spaceIsAscii,
					wordIsAscii: e.flags.wordIsAscii
				};
				se(e, Qe, r);
				const o = {
					dotAll: e.flags.dotAll,
					ignoreCase: e.flags.ignoreCase
				}, s = {
					currentFlags: o,
					prevFlags: null,
					globalFlags: o,
					groupOriginByCopy: /* @__PURE__ */ new Map(),
					groupsByName: /* @__PURE__ */ new Map(),
					multiplexCapturesToLeftByRef: /* @__PURE__ */ new Map(),
					openRefs: /* @__PURE__ */ new Map(),
					reffedNodesByReferencer: /* @__PURE__ */ new Map(),
					subroutineRefMap: r.subroutineRefMap
				};
				return se(e, Ye, s), se(e, Je, {
					groupsByName: s.groupsByName,
					highestOrphanBackref: 0,
					numCapturesToLeft: 0,
					reffedNodesByReferencer: s.reffedNodesByReferencer
				}), e._originMap = s.groupOriginByCopy, e._strategy = r.strategy, e;
			}(T(e, {
				flags: n.flags,
				normalizeUnknownPropertyNames: !0,
				rules: {
					captureGroup: n.rules.captureGroup,
					singleline: n.rules.singleline
				},
				skipBackrefValidation: n.rules.allowOrphanBackrefs,
				unicodePropertyMap: We
			}), {
				accuracy: n.accuracy,
				asciiWordBoundaries: n.rules.asciiWordBoundaries,
				avoidSubclass: n.avoidSubclass,
				bestEffortTarget: n.target
			}), o = gt(r, n), s = function(e, t) {
				const { hiddenCaptures: n, mode: r } = {
					hiddenCaptures: [],
					mode: "plugin",
					...t
				};
				let o = t?.captureTransfers ?? /* @__PURE__ */ new Map();
				if (!new RegExp(ke, "su").test(e)) return {
					pattern: e,
					captureTransfers: o,
					hiddenCaptures: n
				};
				if ("plugin" === r && ge(e, we`\(\?\(DEFINE\)`, he.DEFAULT)) throw new Error("DEFINE groups cannot be used with recursion");
				const s = [], a = ge(e, we`\\[1-9]`, he.DEFAULT), i = /* @__PURE__ */ new Map(), l = [];
				let c, u = !1, h = 0, p = 0;
				for (Se.lastIndex = 0; c = Se.exec(e);) {
					const { 0: t, groups: { captureName: d, rDepth: g, gRNameOrNum: f, gRDepth: m } } = c;
					if ("[" === t) h++;
					else if (h) "]" === t && h--;
					else {
						if (g) {
							if (xe(g), u) throw new Error(ve);
							if (a) throw new Error(("external" === r ? "Backrefs" : "Numbered backrefs") + " cannot be used with global recursion");
							const t = e.slice(0, c.index), i = e.slice(Se.lastIndex);
							if (ge(i, ke, he.DEFAULT)) throw new Error(ve);
							const l = +g - 1;
							e = Ae(t, i, l, !1, n, s, p), o = Ie(o, t, l, s.length, 0, p);
							break;
						}
						if (f) {
							xe(m);
							let h = !1;
							for (const e of l) if (e.name === f || e.num === +f) {
								if (h = !0, e.hasRecursedWithin) throw new Error(ve);
								break;
							}
							if (!h) throw new Error(we`Recursive \g cannot be used outside the referenced group "${"external" === r ? f : we`\g<${f}&R=${m}>`}"`);
							const d = i.get(f), g = fe(e, d);
							if (a && ge(g, we`${_e}|\((?!\?)`, he.DEFAULT)) throw new Error(("external" === r ? "Backrefs" : "Numbered backrefs") + " cannot be used with recursion of capturing groups");
							const y = e.slice(d, c.index), b = g.slice(y.length + t.length), w = s.length, k = +m - 1, _ = Ae(y, b, k, !0, n, s, p);
							o = Ie(o, y, k, s.length - w, w, p), e = `${e.slice(0, d)}${_}${e.slice(d + g.length)}`, Se.lastIndex += _.length - t.length - y.length - b.length, l.forEach((e) => e.hasRecursedWithin = !0), u = !0;
						} else if (d) p++, i.set(String(p), Se.lastIndex), i.set(d, Se.lastIndex), l.push({
							num: p,
							name: d
						});
						else if ("(" === t[0]) {
							const e = "(" === t;
							e && (p++, i.set(String(p), Se.lastIndex)), l.push(e ? { num: p } : {});
						} else ")" === t && l.pop();
					}
				}
				return n.push(...s), {
					pattern: e,
					captureTransfers: o,
					hiddenCaptures: n
				};
			}(o.pattern, {
				captureTransfers: o._captureTransfers,
				hiddenCaptures: o._hiddenCaptures,
				mode: "external"
			}), a = function(e, t) {
				const n = t?.hiddenCaptures ?? [];
				let r = t?.captureTransfers ?? /* @__PURE__ */ new Map();
				if (!/\(\?>/.test(e)) return {
					pattern: e,
					captureTransfers: r,
					hiddenCaptures: n
				};
				const o = [0], s = [];
				let a, i = 0, l = 0, c = NaN;
				do {
					a = !1;
					let t, u = 0, h = 0, p = !1;
					for (me.lastIndex = Number.isNaN(c) ? 0 : c + 7; t = me.exec(e);) {
						const { 0: d, index: g, groups: { capturingStart: f, noncapturingStart: m } } = t;
						if ("[" === d) u++;
						else if (u) "]" === d && u--;
						else if ("(?>" !== d || p) {
							if (p && m) h++;
							else if (f) p ? h++ : (i++, o.push(i + l));
							else if (")" === d && p) {
								if (!h) {
									l++;
									const t = i + l;
									if (e = `${e.slice(0, c)}(?:(?=(${e.slice(c + 3, g)}))<$$${t}>)${e.slice(g + 1)}`, a = !0, s.push(t), ce(n, t), r.size) {
										const e = /* @__PURE__ */ new Map();
										r.forEach((n, r) => {
											e.set(r >= t ? r + 1 : r, n.map((e) => e >= t ? e + 1 : e));
										}), r = e;
									}
									break;
								}
								h--;
							}
						} else c = g, p = !0;
					}
				} while (a);
				return n.push(...s), e = pe(e, String.raw`\\(?<backrefNum>[1-9]\d*)|<\$\$(?<wrappedBackrefNum>\d+)>`, ({ 0: e, groups: { backrefNum: t, wrappedBackrefNum: n } }) => {
					if (t) {
						const n = +t;
						if (n > o.length - 1) throw new Error(`Backref "${e}" greater than number of captures`);
						return `\\${o[n]}`;
					}
					return `\\${n}`;
				}, he.DEFAULT), {
					pattern: e,
					captureTransfers: r,
					hiddenCaptures: n
				};
			}(function(e) {
				if (!new RegExp(`${ye}\\+`).test(e)) return { pattern: e };
				const t = [];
				let n, r = null, o = null, s = "", a = 0;
				for (be.lastIndex = 0; n = be.exec(e);) {
					const { 0: i, index: l, groups: { qBase: c, qMod: u, invalidQ: h } } = n;
					if ("[" === i) a || (o = l), a++;
					else if ("]" === i) a ? a-- : o = null;
					else if (!a) if ("+" === u && s && !s.startsWith("(")) {
						if (h) throw new Error(`Invalid quantifier "${i}"`);
						let t = -1;
						if (/^\{\d+\}$/.test(c)) e = ue(e, l + c.length, u, "");
						else {
							if (")" === s || "]" === s) {
								const t = ")" === s ? r : o;
								if (null === t) throw new Error(`Invalid unmatched "${s}"`);
								e = `${e.slice(0, t)}(?>${e.slice(t, l)}${c})${e.slice(l + i.length)}`;
							} else e = `${e.slice(0, l - s.length)}(?>${s}${c})${e.slice(l + i.length)}`;
							t += 4;
						}
						be.lastIndex += t;
					} else "(" === i[0] ? t.push(l) : ")" === i && (r = t.length ? t.pop() : null);
					s = i;
				}
				return { pattern: e };
			}(s.pattern).pattern, {
				captureTransfers: s.captureTransfers,
				hiddenCaptures: s.hiddenCaptures
			}), i = {
				pattern: a.pattern,
				flags: `${n.hasIndices ? "d" : ""}${n.global ? "g" : ""}${o.flags}${o.options.disable.v ? "u" : "v"}`
			};
			if (n.avoidSubclass) {
				if (n.lazyCompileLength !== 1 / 0) throw new Error("Lazy compilation requires subclass");
			} else {
				const e = a.hiddenCaptures.sort((e, t) => e - t), t = Array.from(a.captureTransfers), o = r._strategy, s = i.pattern.length >= n.lazyCompileLength;
				(e.length || t.length || o || s) && (i.options = {
					...e.length && { hiddenCaptures: e },
					...t.length && { transfers: t },
					...o && { strategy: o },
					...s && { lazyCompile: s }
				});
			}
			return i;
		}(e, t);
		/*! Changed by Anthropic on 2026-11-06: @shikijs/engine-javascript@3.23.0 dist/shared/engine-javascript.hzpS1_41.mjs */
		return n.options ? new Et(n.pattern, n.flags, n.options) : new RegExp(n.pattern, n.flags);
	}
	const Pt = 4294967295;
	let Lt = 0;
	const $t = new TextEncoder(), Rt = new TextDecoder(), Mt = /* @__PURE__ */ new Uint8Array(8192);
	function Tt(e) {
		const { read: t, written: n } = $t.encodeInto(e, Mt);
		return t === e.length && n === t ? Rt.decode(Mt.subarray(0, n)) : e;
	}
	function Ot(e, t) {
		return {
			index: e,
			captureIndices: t.map((e) => null == e ? {
				start: Pt,
				end: Pt,
				length: 0
			} : {
				start: e[0],
				end: e[1],
				length: e[1] - e[0]
			})
		};
	}
	var Gt = class {
		constructor(e, t = {}) {
			this.patterns = e, this.options = t;
			const { forgiving: n = !1, cache: r, regexConstructor: o } = t;
			if (!o) throw new Error("Option `regexConstructor` is not provided");
			this.regexps = e.map((e) => {
				if ("string" != typeof e) return e;
				const t = r?.get(e);
				if (t) {
					if (t instanceof RegExp) return t;
					if (n) return null;
					throw t;
				}
				try {
					const t = o(e);
					return r?.set(e, t), t;
				} catch (s) {
					if (r?.set(e, s), n) return null;
					throw s;
				}
			}), this.memo = this.regexps.map((e) => function(e) {
				return !(null == e || e.sticky || e.rawOptions && e.rawOptions.strategy);
			}(e) ? {
				stringId: 0,
				from: 0,
				index: -1,
				indices: null
			} : null);
		}
		regexps;
		memo;
		findNextMatchSync(e, t, n) {
			const r = "string" == typeof e ? e : e.content, o = "string" != typeof e && e.id > 0 ? e.id : 0;
			let s = -1, a = 0, i = null;
			for (let c = 0; c < this.regexps.length; c++) {
				const e = this.regexps[c];
				if (e) try {
					let n, l;
					const u = 0 !== o ? this.memo[c] : null;
					if (null !== u && u.stringId === o && u.from <= t && (-1 === u.index || u.index >= t)) n = u.index, l = u.indices;
					else {
						e.lastIndex = t;
						const s = e.exec(r);
						n = s ? s.index : -1, l = s ? s.indices : null, null !== u && (u.stringId = o, u.from = t, u.index = n, u.indices = l);
					}
					if (-1 === n) continue;
					if (n === t) return Ot(c, l);
					(-1 === s || n < a) && (s = c, a = n, i = l);
				} catch (l) {
					if (this.options.forgiving) continue;
					throw l;
				}
			}
			return -1 === s ? null : Ot(s, i);
		}
	};
	/*! Changed by Anthropic on 2026-11-06: @shikijs/engine-javascript@3.23.0 dist/engine-compile.mjs */ const Bt = {
		fg: "hsl(220, 15%, 93%)",
		comment: "hsl(220, 10%, 55%)",
		punctuation: "hsl(220, 15%, 85%)",
		keyword: "hsl(280, 85%, 72%)",
		string: "hsl(95, 75%, 65%)",
		regex: "hsl(95, 70%, 63%)",
		number: "hsl(180, 80%, 65%)",
		property: "hsl(355, 85%, 72%)",
		attrName: "hsl(355, 80%, 70%)",
		function: "hsl(210, 100%, 72%)",
		variable: "hsl(30, 95%, 68%)",
		parameter: "hsl(30, 90%, 67%)"
	}, Dt = {
		fg: "hsl(220, 20%, 10%)",
		comment: "hsl(220, 10%, 48%)",
		punctuation: "hsl(220, 15%, 20%)",
		keyword: "hsl(280, 100%, 38%)",
		string: "hsl(120, 100%, 25%)",
		regex: "hsl(120, 90%, 27%)",
		number: "hsl(180, 100%, 25%)",
		property: "hsl(355, 90%, 38%)",
		attrName: "hsl(355, 85%, 40%)",
		function: "hsl(215, 100%, 38%)",
		variable: "hsl(25, 100%, 35%)",
		parameter: "hsl(25, 95%, 37%)"
	};
	function Ft(e, t, n) {
		return {
			name: e,
			type: t,
			fg: n.fg,
			bg: "transparent",
			settings: [
				{ settings: { foreground: n.fg } },
				{
					scope: ["comment", "punctuation.definition.comment"],
					settings: { foreground: n.comment }
				},
				{
					scope: [
						"punctuation",
						"meta.brace",
						"entity.name.namespace"
					],
					settings: { foreground: n.punctuation }
				},
				{
					scope: [
						"keyword",
						"storage",
						"variable.language",
						"markup.heading",
						"punctuation.definition.heading.markdown"
					],
					settings: { foreground: n.keyword }
				},
				{
					scope: ["keyword.operator"],
					settings: { foreground: n.fg }
				},
				{
					scope: [
						"keyword.operator.expression",
						"keyword.operator.new",
						"keyword.operator.word",
						"keyword.operator.logical.python"
					],
					settings: { foreground: n.keyword }
				},
				{
					scope: ["string", "punctuation.definition.string"],
					settings: { foreground: n.string }
				},
				{
					scope: ["string.regexp"],
					settings: { foreground: n.regex }
				},
				{
					scope: [
						"constant.numeric",
						"constant.language",
						"constant.character",
						"constant.other.symbol"
					],
					settings: { foreground: n.number }
				},
				{
					scope: [
						"entity.name.tag",
						"support.type.property-name",
						"meta.object-literal.key"
					],
					settings: { foreground: n.property }
				},
				{
					scope: ["entity.other.attribute-name"],
					settings: { foreground: n.attrName }
				},
				{
					scope: ["entity.name.function", "support.function"],
					settings: { foreground: n.function }
				},
				{
					scope: ["variable.parameter"],
					settings: { foreground: n.parameter }
				},
				{
					scope: ["variable.other.normal", "punctuation.definition.variable"],
					settings: { foreground: n.variable }
				},
				{
					scope: [
						"entity.name.type",
						"entity.name.class",
						"entity.other.inherited-class",
						"support.class",
						"support.type"
					],
					settings: { foreground: n.variable }
				},
				{
					scope: ["markup.deleted"],
					settings: { foreground: n.property }
				},
				{
					scope: ["markup.inserted"],
					settings: { foreground: n.string }
				},
				{
					scope: ["markup.underline.link"],
					settings: { foreground: n.number }
				},
				{
					scope: ["log.error", "log.exceptiontype"],
					settings: { foreground: n.property }
				},
				{
					scope: ["log.warning"],
					settings: { foreground: n.variable }
				},
				{
					scope: ["log.exception"],
					settings: { foreground: n.comment }
				},
				{
					scope: ["keyword.other.important"],
					settings: {
						foreground: n.property,
						fontStyle: "bold"
					}
				}
			]
		};
	}
	const Ut = "claude-chat-dark", jt = "claude-chat-light", Wt = Ft(Ut, "dark", Bt), zt = Ft(jt, "light", Dt);
	function qt(e) {
		return {
			from: 0,
			lines: [],
			error: e
		};
	}
	function Ht(e) {
		return function(e) {
			return {
				[Ut]: Bt,
				[jt]: Dt
			}[e];
		}(e) ? 8192 : 1e3;
	}
	var Vt = class extends Error {
		constructor(e) {
			super(e), this.name = "ShikiError";
		}
	};
	function Xt(e) {
		return Array.isArray(e) ? function(e) {
			let t = [];
			for (let n = 0, r = e.length; n < r; n++) t[n] = Xt(e[n]);
			return t;
		}(e) : e instanceof RegExp ? e : "object" == typeof e ? function(e) {
			let t = {};
			for (let n in e) t[n] = Xt(e[n]);
			return t;
		}(e) : e;
	}
	function Kt(e, ...t) {
		return t.forEach((t) => {
			for (let n in t) e[n] = t[n];
		}), e;
	}
	function Zt(e) {
		const t = ~e.lastIndexOf("/") || ~e.lastIndexOf("\\");
		return 0 === t ? e : ~t === e.length - 1 ? Zt(e.substring(0, e.length - 1)) : e.substr(1 + ~t);
	}
	var Qt = /\$(\d+)|\${(\d+):\/(downcase|upcase)}/g, Yt = class {
		static hasCaptures(e) {
			return null !== e && (Qt.lastIndex = 0, Qt.test(e));
		}
		static replaceCaptures(e, t, n) {
			return e.replace(Qt, (e, r, o, s) => {
				let a = n[parseInt(r || o, 10)];
				if (!a) return e;
				{
					let e = t.substring(a.start, a.end);
					for (; "." === e[0];) e = e.substring(1);
					switch (s) {
						case "downcase": return e.toLowerCase();
						case "upcase": return e.toUpperCase();
						default: return e;
					}
				}
			});
		}
	};
	function Jt(e, t) {
		return e < t ? -1 : e > t ? 1 : 0;
	}
	function en(e, t) {
		if (null === e && null === t) return 0;
		if (!e) return -1;
		if (!t) return 1;
		let n = e.length, r = t.length;
		if (n === r) {
			for (let r = 0; r < n; r++) {
				let n = Jt(e[r], t[r]);
				if (0 !== n) return n;
			}
			return 0;
		}
		return n - r;
	}
	function tn(e) {
		return !!/^#[0-9a-f]{6}$/i.test(e) || !!/^#[0-9a-f]{8}$/i.test(e) || !!/^#[0-9a-f]{3}$/i.test(e) || !!/^#[0-9a-f]{4}$/i.test(e);
	}
	function nn(e) {
		return e.replace(/[\-\\\{\}\*\+\?\|\^\$\.\,\[\]\(\)\#\s]/g, "\\$&");
	}
	var rn = class {
		constructor(e) {
			this.fn = e;
		}
		cache = /* @__PURE__ */ new Map();
		get(e) {
			if (this.cache.has(e)) return this.cache.get(e);
			const t = this.fn(e);
			return this.cache.set(e, t), t;
		}
	}, on = class {
		constructor(e, t, n) {
			this._colorMap = e, this._defaults = t, this._root = n;
		}
		static createFromRawTheme(e, t) {
			return this.createFromParsedTheme(function(e) {
				if (!e) return [];
				if (!e.settings || !Array.isArray(e.settings)) return [];
				let t = e.settings, n = [], r = 0;
				for (let o = 0, s = t.length; o < s; o++) {
					let e, s = t[o];
					if (!s.settings) continue;
					if ("string" == typeof s.scope) {
						let t = s.scope;
						t = t.replace(/^[,]+/, ""), t = t.replace(/[,]+$/, ""), e = t.split(",");
					} else e = Array.isArray(s.scope) ? s.scope : [""];
					let a = -1;
					if ("string" == typeof s.settings.fontStyle) {
						a = 0;
						let e = s.settings.fontStyle.split(" ");
						for (let t = 0, n = e.length; t < n; t++) switch (e[t]) {
							case "italic":
								a |= 1;
								break;
							case "bold":
								a |= 2;
								break;
							case "underline":
								a |= 4;
								break;
							case "strikethrough": a |= 8;
						}
					}
					let i = null;
					"string" == typeof s.settings.foreground && tn(s.settings.foreground) && (i = s.settings.foreground);
					let l = null;
					"string" == typeof s.settings.background && tn(s.settings.background) && (l = s.settings.background);
					for (let t = 0, c = e.length; t < c; t++) {
						let s = e[t].trim().split(" "), c = s[s.length - 1], u = null;
						s.length > 1 && (u = s.slice(0, s.length - 1), u.reverse()), n[r++] = new cn(c, u, o, a, i, l);
					}
				}
				return n;
			}(e), t);
		}
		static createFromParsedTheme(e, t) {
			return function(e, t) {
				e.sort((e, t) => {
					let n = Jt(e.scope, t.scope);
					return 0 !== n ? n : (n = en(e.parentScopes, t.parentScopes), 0 !== n ? n : e.index - t.index);
				});
				let n = 0, r = "#000000", o = "#ffffff";
				for (; e.length >= 1 && "" === e[0].scope;) {
					let t = e.shift();
					-1 !== t.fontStyle && (n = t.fontStyle), null !== t.foreground && (r = t.foreground), null !== t.background && (o = t.background);
				}
				let s = new hn(t), a = new ln(n, s.getId(r), s.getId(o)), i = new gn(new dn(0, null, -1, 0, 0), []);
				for (let l = 0, c = e.length; l < c; l++) {
					let t = e[l];
					i.insert(0, t.scope, t.parentScopes, t.fontStyle, s.getId(t.foreground), s.getId(t.background));
				}
				return new on(s, a, i);
			}(e, t);
		}
		_cachedMatchRoot = new rn((e) => this._root.match(e));
		getColorMap() {
			return this._colorMap.getColorMap();
		}
		getDefaults() {
			return this._defaults;
		}
		match(e) {
			if (null === e) return this._defaults;
			const t = e.scopeName, n = this._cachedMatchRoot.get(t).find((t) => function(e, t) {
				if (0 === t.length) return !0;
				for (let n = 0; n < t.length; n++) {
					let r = t[n], o = !1;
					if (">" === r) {
						if (n === t.length - 1) return !1;
						r = t[++n], o = !0;
					}
					for (; e && !an(e.scopeName, r);) {
						if (o) return !1;
						e = e.parent;
					}
					if (!e) return !1;
					e = e.parent;
				}
				return !0;
			}(e.parent, t.parentScopes));
			return n ? new ln(n.fontStyle, n.foreground, n.background) : null;
		}
	}, sn = class e {
		constructor(e, t) {
			this.parent = e, this.scopeName = t;
		}
		static push(t, n) {
			for (const r of n) t = new e(t, r);
			return t;
		}
		static from(...t) {
			let n = null;
			for (let r = 0; r < t.length; r++) n = new e(n, t[r]);
			return n;
		}
		push(t) {
			return new e(this, t);
		}
		getSegments() {
			let e = this;
			const t = [];
			for (; e;) t.push(e.scopeName), e = e.parent;
			return t.reverse(), t;
		}
		toString() {
			return this.getSegments().join(" ");
		}
		extends(e) {
			return this === e || null !== this.parent && this.parent.extends(e);
		}
		getExtensionIfDefined(e) {
			const t = [];
			let n = this;
			for (; n && n !== e;) t.push(n.scopeName), n = n.parent;
			return n === e ? t.reverse() : void 0;
		}
	};
	function an(e, t) {
		return t === e || e.startsWith(t) && "." === e[t.length];
	}
	var ln = class {
		constructor(e, t, n) {
			this.fontStyle = e, this.foregroundId = t, this.backgroundId = n;
		}
	};
	var cn = class {
		constructor(e, t, n, r, o, s) {
			this.scope = e, this.parentScopes = t, this.index = n, this.fontStyle = r, this.foreground = o, this.background = s;
		}
	}, un = ((e) => (e[e.NotSet = -1] = "NotSet", e[e.None = 0] = "None", e[e.Italic = 1] = "Italic", e[e.Bold = 2] = "Bold", e[e.Underline = 4] = "Underline", e[e.Strikethrough = 8] = "Strikethrough", e))(un || {});
	var hn = class {
		_isFrozen;
		_lastColorId;
		_id2color;
		_color2id;
		constructor(e) {
			if (this._lastColorId = 0, this._id2color = [], this._color2id = Object.create(null), Array.isArray(e)) {
				this._isFrozen = !0;
				for (let t = 0, n = e.length; t < n; t++) this._color2id[e[t]] = t, this._id2color[t] = e[t];
			} else this._isFrozen = !1;
		}
		getId(e) {
			if (null === e) return 0;
			e = e.toUpperCase();
			let t = this._color2id[e];
			if (t) return t;
			if (this._isFrozen) throw new Error(`Missing color in color map - ${e}`);
			return t = ++this._lastColorId, this._color2id[e] = t, this._id2color[t] = e, t;
		}
		getColorMap() {
			return this._id2color.slice(0);
		}
	}, pn = Object.freeze([]), dn = class e {
		scopeDepth;
		parentScopes;
		fontStyle;
		foreground;
		background;
		constructor(e, t, n, r, o) {
			this.scopeDepth = e, this.parentScopes = t || pn, this.fontStyle = n, this.foreground = r, this.background = o;
		}
		clone() {
			return new e(this.scopeDepth, this.parentScopes, this.fontStyle, this.foreground, this.background);
		}
		static cloneArr(e) {
			let t = [];
			for (let n = 0, r = e.length; n < r; n++) t[n] = e[n].clone();
			return t;
		}
		acceptOverwrite(e, t, n, r) {
			this.scopeDepth > e || (this.scopeDepth = e), -1 !== t && (this.fontStyle = t), 0 !== n && (this.foreground = n), 0 !== r && (this.background = r);
		}
	}, gn = class e {
		constructor(e, t = [], n = {}) {
			this._mainRule = e, this._children = n, this._rulesWithParentScopes = t;
		}
		_rulesWithParentScopes;
		static _cmpBySpecificity(e, t) {
			if (e.scopeDepth !== t.scopeDepth) return t.scopeDepth - e.scopeDepth;
			let n = 0, r = 0;
			for (; ">" === e.parentScopes[n] && n++, ">" === t.parentScopes[r] && r++, !(n >= e.parentScopes.length || r >= t.parentScopes.length);) {
				const o = t.parentScopes[r].length - e.parentScopes[n].length;
				if (0 !== o) return o;
				n++, r++;
			}
			return t.parentScopes.length - e.parentScopes.length;
		}
		match(t) {
			if ("" !== t) {
				let e, n, r = t.indexOf(".");
				if (-1 === r ? (e = t, n = "") : (e = t.substring(0, r), n = t.substring(r + 1)), this._children.hasOwnProperty(e)) return this._children[e].match(n);
			}
			const n = this._rulesWithParentScopes.concat(this._mainRule);
			return n.sort(e._cmpBySpecificity), n;
		}
		insert(t, n, r, o, s, a) {
			if ("" === n) return void this._doInsertHere(t, r, o, s, a);
			let i, l, c, u = n.indexOf(".");
			-1 === u ? (i = n, l = "") : (i = n.substring(0, u), l = n.substring(u + 1)), this._children.hasOwnProperty(i) ? c = this._children[i] : (c = new e(this._mainRule.clone(), dn.cloneArr(this._rulesWithParentScopes)), this._children[i] = c), c.insert(t + 1, l, r, o, s, a);
		}
		_doInsertHere(e, t, n, r, o) {
			if (null !== t) {
				for (let s = 0, a = this._rulesWithParentScopes.length; s < a; s++) {
					let a = this._rulesWithParentScopes[s];
					if (0 === en(a.parentScopes, t)) return void a.acceptOverwrite(e, n, r, o);
				}
				-1 === n && (n = this._mainRule.fontStyle), 0 === r && (r = this._mainRule.foreground), 0 === o && (o = this._mainRule.background), this._rulesWithParentScopes.push(new dn(e, t, n, r, o));
			} else this._mainRule.acceptOverwrite(e, n, r, o);
		}
	}, fn = class e {
		static toBinaryStr(e) {
			return e.toString(2).padStart(32, "0");
		}
		static print(t) {
			e.getLanguageId(t), e.getTokenType(t), e.getFontStyle(t), e.getForeground(t), e.getBackground(t);
		}
		static getLanguageId(e) {
			return (255 & e) >>> 0;
		}
		static getTokenType(e) {
			return (768 & e) >>> 8;
		}
		static containsBalancedBrackets(e) {
			return !!(1024 & e);
		}
		static getFontStyle(e) {
			return (30720 & e) >>> 11;
		}
		static getForeground(e) {
			return (16744448 & e) >>> 15;
		}
		static getBackground(e) {
			return (4278190080 & e) >>> 24;
		}
		static set(t, n, r, o, s, a, i) {
			let l = e.getLanguageId(t), c = e.getTokenType(t), u = e.containsBalancedBrackets(t) ? 1 : 0, h = e.getFontStyle(t), p = e.getForeground(t), d = e.getBackground(t);
			return 0 !== n && (l = n), 8 !== r && (c = r), null !== o && (u = o ? 1 : 0), -1 !== s && (h = s), 0 !== a && (p = a), 0 !== i && (d = i), (l | c << 8 | u << 10 | h << 11 | p << 15 | d << 24) >>> 0;
		}
	};
	function mn(e) {
		return e;
	}
	function yn(e, t) {
		const n = [], r = function(e) {
			let t = /([LR]:|[\w\.:][\w\.:\-]*|[\,\|\-\(\)])/g, n = t.exec(e);
			return { next: () => {
				if (!n) return null;
				const r = n[0];
				return n = t.exec(e), r;
			} };
		}(e);
		let o = r.next();
		for (; null !== o;) {
			let e = 0;
			if (2 === o.length && ":" === o.charAt(1)) {
				switch (o.charAt(0)) {
					case "R":
						e = 1;
						break;
					case "L": e = -1;
				}
				o = r.next();
			}
			let t = a();
			if (n.push({
				matcher: t,
				priority: e
			}), "," !== o) break;
			o = r.next();
		}
		return n;
		function s() {
			if ("-" === o) {
				o = r.next();
				const e = s();
				return (t) => !!e && !e(t);
			}
			if ("(" === o) {
				o = r.next();
				const e = function() {
					const e = [];
					let t = a();
					for (; t && (e.push(t), "|" === o || "," === o);) {
						do
							o = r.next();
						while ("|" === o || "," === o);
						t = a();
					}
					return (t) => e.some((e) => e(t));
				}();
				return ")" === o && (o = r.next()), e;
			}
			if (bn(o)) {
				const e = [];
				do
					e.push(o), o = r.next();
				while (bn(o));
				return (n) => t(e, n);
			}
			return null;
		}
		function a() {
			const e = [];
			let t = s();
			for (; t;) e.push(t), t = s();
			return (t) => e.every((e) => e(t));
		}
	}
	function bn(e) {
		return !!e && !!e.match(/[\w\.:]+/);
	}
	function wn(e) {
		"function" == typeof e.dispose && e.dispose();
	}
	var kn = class {
		constructor(e) {
			this.scopeName = e;
		}
		toKey() {
			return this.scopeName;
		}
	}, _n = class {
		constructor(e, t) {
			this.scopeName = e, this.ruleName = t;
		}
		toKey() {
			return `${this.scopeName}#${this.ruleName}`;
		}
	}, Cn = class {
		_references = [];
		_seenReferenceKeys = /* @__PURE__ */ new Set();
		get references() {
			return this._references;
		}
		visitedRule = /* @__PURE__ */ new Set();
		add(e) {
			const t = e.toKey();
			this._seenReferenceKeys.has(t) || (this._seenReferenceKeys.add(t), this._references.push(e));
		}
	}, Sn = class {
		constructor(e, t) {
			this.repo = e, this.initialScopeName = t, this.seenFullScopeRequests.add(this.initialScopeName), this.Q = [new kn(this.initialScopeName)];
		}
		seenFullScopeRequests = /* @__PURE__ */ new Set();
		seenPartialScopeRequests = /* @__PURE__ */ new Set();
		Q;
		processQueue() {
			const e = this.Q;
			this.Q = [];
			const t = new Cn();
			for (const n of e) vn(n, this.initialScopeName, this.repo, t);
			for (const n of t.references) if (n instanceof kn) {
				if (this.seenFullScopeRequests.has(n.scopeName)) continue;
				this.seenFullScopeRequests.add(n.scopeName), this.Q.push(n);
			} else {
				if (this.seenFullScopeRequests.has(n.scopeName)) continue;
				if (this.seenPartialScopeRequests.has(n.toKey())) continue;
				this.seenPartialScopeRequests.add(n.toKey()), this.Q.push(n);
			}
		}
	};
	function vn(e, t, n, r) {
		const o = n.lookup(e.scopeName);
		if (!o) {
			if (e.scopeName === t) throw new Error(`No grammar provided for <${t}>`);
			return;
		}
		const s = n.lookup(t);
		e instanceof kn ? An({
			baseGrammar: s,
			selfGrammar: o
		}, r) : xn(e.ruleName, {
			baseGrammar: s,
			selfGrammar: o,
			repository: o.repository
		}, r);
		const a = n.injections(e.scopeName);
		if (a) for (const i of a) r.add(new kn(i));
	}
	function xn(e, t, n) {
		if (t.repository && t.repository[e]) En([t.repository[e]], t, n);
	}
	function An(e, t) {
		e.selfGrammar.patterns && Array.isArray(e.selfGrammar.patterns) && En(e.selfGrammar.patterns, {
			...e,
			repository: e.selfGrammar.repository
		}, t), e.selfGrammar.injections && En(Object.values(e.selfGrammar.injections), {
			...e,
			repository: e.selfGrammar.repository
		}, t);
	}
	function En(e, t, n) {
		for (const r of e) {
			if (n.visitedRule.has(r)) continue;
			n.visitedRule.add(r);
			const e = r.repository ? Kt({}, t.repository, r.repository) : t.repository;
			Array.isArray(r.patterns) && En(r.patterns, {
				...t,
				repository: e
			}, n);
			const o = r.include;
			if (!o) continue;
			const s = Rn(o);
			switch (s.kind) {
				case 0:
					An({
						...t,
						selfGrammar: t.baseGrammar
					}, n);
					break;
				case 1:
					An(t, n);
					break;
				case 2:
					xn(s.ruleName, {
						...t,
						repository: e
					}, n);
					break;
				case 3:
				case 4:
					const r = s.scopeName === t.selfGrammar.scopeName ? t.selfGrammar : s.scopeName === t.baseGrammar.scopeName ? t.baseGrammar : void 0;
					if (r) {
						const o = {
							baseGrammar: t.baseGrammar,
							selfGrammar: r,
							repository: e
						};
						4 === s.kind ? xn(s.ruleName, o, n) : An(o, n);
					} else 4 === s.kind ? n.add(new _n(s.scopeName, s.ruleName)) : n.add(new kn(s.scopeName));
			}
		}
	}
	var Nn = class {
		kind = 0;
	}, In = class {
		kind = 1;
	}, Pn = class {
		constructor(e) {
			this.ruleName = e;
		}
		kind = 2;
	}, Ln = class {
		constructor(e) {
			this.scopeName = e;
		}
		kind = 3;
	}, $n = class {
		constructor(e, t) {
			this.scopeName = e, this.ruleName = t;
		}
		kind = 4;
	};
	function Rn(e) {
		if ("$base" === e) return new Nn();
		if ("$self" === e) return new In();
		const t = e.indexOf("#");
		return -1 === t ? new Ln(e) : 0 === t ? new Pn(e.substring(1)) : new $n(e.substring(0, t), e.substring(t + 1));
	}
	var Mn = /\\(\d+)/, Tn = /\\(\d+)/g;
	var On = class {
		$location;
		id;
		_nameIsCapturing;
		_name;
		_contentNameIsCapturing;
		_contentName;
		constructor(e, t, n, r) {
			this.$location = e, this.id = t, this._name = n || null, this._nameIsCapturing = Yt.hasCaptures(this._name), this._contentName = r || null, this._contentNameIsCapturing = Yt.hasCaptures(this._contentName);
		}
		get debugName() {
			const e = this.$location ? `${Zt(this.$location.filename)}:${this.$location.line}` : "unknown";
			return `${this.constructor.name}#${this.id} @ ${e}`;
		}
		getName(e, t) {
			return this._nameIsCapturing && null !== this._name && null !== e && null !== t ? Yt.replaceCaptures(this._name, e, t) : this._name;
		}
		getContentName(e, t) {
			return this._contentNameIsCapturing && null !== this._contentName ? Yt.replaceCaptures(this._contentName, e, t) : this._contentName;
		}
	}, Gn = class extends On {
		retokenizeCapturedWithRuleId;
		constructor(e, t, n, r, o) {
			super(e, t, n, r), this.retokenizeCapturedWithRuleId = o;
		}
		dispose() {}
		collectPatterns(e, t) {
			throw new Error("Not supported!");
		}
		compile(e, t) {
			throw new Error("Not supported!");
		}
		compileAG(e, t, n, r) {
			throw new Error("Not supported!");
		}
	}, Bn = class extends On {
		_match;
		captures;
		_cachedCompiledPatterns;
		constructor(e, t, n, r, o) {
			super(e, t, n, null), this._match = new Wn(r, this.id), this.captures = o, this._cachedCompiledPatterns = null;
		}
		dispose() {
			this._cachedCompiledPatterns && (this._cachedCompiledPatterns.dispose(), this._cachedCompiledPatterns = null);
		}
		get debugMatchRegExp() {
			return `${this._match.source}`;
		}
		collectPatterns(e, t) {
			t.push(this._match);
		}
		compile(e, t) {
			return this._getCachedCompiledPatterns(e).compile(e);
		}
		compileAG(e, t, n, r) {
			return this._getCachedCompiledPatterns(e).compileAG(e, n, r);
		}
		_getCachedCompiledPatterns(e) {
			return this._cachedCompiledPatterns || (this._cachedCompiledPatterns = new zn(), this.collectPatterns(e, this._cachedCompiledPatterns)), this._cachedCompiledPatterns;
		}
	}, Dn = class extends On {
		hasMissingPatterns;
		patterns;
		_cachedCompiledPatterns;
		constructor(e, t, n, r, o) {
			super(e, t, n, r), this.patterns = o.patterns, this.hasMissingPatterns = o.hasMissingPatterns, this._cachedCompiledPatterns = null;
		}
		dispose() {
			this._cachedCompiledPatterns && (this._cachedCompiledPatterns.dispose(), this._cachedCompiledPatterns = null);
		}
		collectPatterns(e, t) {
			for (const n of this.patterns) e.getRule(n).collectPatterns(e, t);
		}
		compile(e, t) {
			return this._getCachedCompiledPatterns(e).compile(e);
		}
		compileAG(e, t, n, r) {
			return this._getCachedCompiledPatterns(e).compileAG(e, n, r);
		}
		_getCachedCompiledPatterns(e) {
			return this._cachedCompiledPatterns || (this._cachedCompiledPatterns = new zn(), this.collectPatterns(e, this._cachedCompiledPatterns)), this._cachedCompiledPatterns;
		}
	}, Fn = class extends On {
		_begin;
		beginCaptures;
		_end;
		endHasBackReferences;
		endCaptures;
		applyEndPatternLast;
		hasMissingPatterns;
		patterns;
		_cachedCompiledPatterns;
		constructor(e, t, n, r, o, s, a, i, l, c) {
			super(e, t, n, r), this._begin = new Wn(o, this.id), this.beginCaptures = s, this._end = new Wn(a || "￿", -1), this.endHasBackReferences = this._end.hasBackReferences, this.endCaptures = i, this.applyEndPatternLast = l || !1, this.patterns = c.patterns, this.hasMissingPatterns = c.hasMissingPatterns, this._cachedCompiledPatterns = null;
		}
		dispose() {
			this._cachedCompiledPatterns && (this._cachedCompiledPatterns.dispose(), this._cachedCompiledPatterns = null);
		}
		get debugBeginRegExp() {
			return `${this._begin.source}`;
		}
		get debugEndRegExp() {
			return `${this._end.source}`;
		}
		getEndWithResolvedBackReferences(e, t) {
			return this._end.resolveBackReferences(e, t);
		}
		collectPatterns(e, t) {
			t.push(this._begin);
		}
		compile(e, t) {
			return this._getCachedCompiledPatterns(e, t).compile(e);
		}
		compileAG(e, t, n, r) {
			return this._getCachedCompiledPatterns(e, t).compileAG(e, n, r);
		}
		_getCachedCompiledPatterns(e, t) {
			if (!this._cachedCompiledPatterns) {
				this._cachedCompiledPatterns = new zn();
				for (const t of this.patterns) e.getRule(t).collectPatterns(e, this._cachedCompiledPatterns);
				this.applyEndPatternLast ? this._cachedCompiledPatterns.push(this._end.hasBackReferences ? this._end.clone() : this._end) : this._cachedCompiledPatterns.unshift(this._end.hasBackReferences ? this._end.clone() : this._end);
			}
			return this._end.hasBackReferences && (this.applyEndPatternLast ? this._cachedCompiledPatterns.setSource(this._cachedCompiledPatterns.length() - 1, t) : this._cachedCompiledPatterns.setSource(0, t)), this._cachedCompiledPatterns;
		}
	}, Un = class extends On {
		_begin;
		beginCaptures;
		whileCaptures;
		_while;
		whileHasBackReferences;
		hasMissingPatterns;
		patterns;
		_cachedCompiledPatterns;
		_cachedCompiledWhilePatterns;
		constructor(e, t, n, r, o, s, a, i, l) {
			super(e, t, n, r), this._begin = new Wn(o, this.id), this.beginCaptures = s, this.whileCaptures = i, this._while = new Wn(a, -2), this.whileHasBackReferences = this._while.hasBackReferences, this.patterns = l.patterns, this.hasMissingPatterns = l.hasMissingPatterns, this._cachedCompiledPatterns = null, this._cachedCompiledWhilePatterns = null;
		}
		dispose() {
			this._cachedCompiledPatterns && (this._cachedCompiledPatterns.dispose(), this._cachedCompiledPatterns = null), this._cachedCompiledWhilePatterns && (this._cachedCompiledWhilePatterns.dispose(), this._cachedCompiledWhilePatterns = null);
		}
		get debugBeginRegExp() {
			return `${this._begin.source}`;
		}
		get debugWhileRegExp() {
			return `${this._while.source}`;
		}
		getWhileWithResolvedBackReferences(e, t) {
			return this._while.resolveBackReferences(e, t);
		}
		collectPatterns(e, t) {
			t.push(this._begin);
		}
		compile(e, t) {
			return this._getCachedCompiledPatterns(e).compile(e);
		}
		compileAG(e, t, n, r) {
			return this._getCachedCompiledPatterns(e).compileAG(e, n, r);
		}
		_getCachedCompiledPatterns(e) {
			if (!this._cachedCompiledPatterns) {
				this._cachedCompiledPatterns = new zn();
				for (const t of this.patterns) e.getRule(t).collectPatterns(e, this._cachedCompiledPatterns);
			}
			return this._cachedCompiledPatterns;
		}
		compileWhile(e, t) {
			return this._getCachedCompiledWhilePatterns(e, t).compile(e);
		}
		compileWhileAG(e, t, n, r) {
			return this._getCachedCompiledWhilePatterns(e, t).compileAG(e, n, r);
		}
		_getCachedCompiledWhilePatterns(e, t) {
			return this._cachedCompiledWhilePatterns || (this._cachedCompiledWhilePatterns = new zn(), this._cachedCompiledWhilePatterns.push(this._while.hasBackReferences ? this._while.clone() : this._while)), this._while.hasBackReferences && this._cachedCompiledWhilePatterns.setSource(0, t || "￿"), this._cachedCompiledWhilePatterns;
		}
	}, jn = class e {
		static createCaptureRule(e, t, n, r, o) {
			return e.registerRule((e) => new Gn(t, e, n, r, o));
		}
		static getCompiledRuleId(t, n, r) {
			return t.id || n.registerRule((o) => {
				if (t.id = o, t.match) return new Bn(t.$vscodeTextmateLocation, t.id, t.name, t.match, e._compileCaptures(t.captures, n, r));
				if (void 0 === t.begin) {
					t.repository && (r = Kt({}, r, t.repository));
					let o = t.patterns;
					return void 0 === o && t.include && (o = [{ include: t.include }]), new Dn(t.$vscodeTextmateLocation, t.id, t.name, t.contentName, e._compilePatterns(o, n, r));
				}
				return t.while ? new Un(t.$vscodeTextmateLocation, t.id, t.name, t.contentName, t.begin, e._compileCaptures(t.beginCaptures || t.captures, n, r), t.while, e._compileCaptures(t.whileCaptures || t.captures, n, r), e._compilePatterns(t.patterns, n, r)) : new Fn(t.$vscodeTextmateLocation, t.id, t.name, t.contentName, t.begin, e._compileCaptures(t.beginCaptures || t.captures, n, r), t.end, e._compileCaptures(t.endCaptures || t.captures, n, r), t.applyEndPatternLast, e._compilePatterns(t.patterns, n, r));
			}), t.id;
		}
		static _compileCaptures(t, n, r) {
			let o = [];
			if (t) {
				let s = 0;
				for (const e in t) {
					if ("$vscodeTextmateLocation" === e) continue;
					const t = parseInt(e, 10);
					t > s && (s = t);
				}
				for (let e = 0; e <= s; e++) o[e] = null;
				for (const a in t) {
					if ("$vscodeTextmateLocation" === a) continue;
					const s = parseInt(a, 10);
					let i = 0;
					t[a].patterns && (i = e.getCompiledRuleId(t[a], n, r)), o[s] = e.createCaptureRule(n, t[a].$vscodeTextmateLocation, t[a].name, t[a].contentName, i);
				}
			}
			return o;
		}
		static _compilePatterns(t, n, r) {
			let o = [];
			if (t) for (let s = 0, a = t.length; s < a; s++) {
				const a = t[s];
				let i = -1;
				if (a.include) {
					const t = Rn(a.include);
					switch (t.kind) {
						case 0:
						case 1:
							i = e.getCompiledRuleId(r[a.include], n, r);
							break;
						case 2:
							let o = r[t.ruleName];
							o && (i = e.getCompiledRuleId(o, n, r));
							break;
						case 3:
						case 4:
							const s = t.scopeName, l = 4 === t.kind ? t.ruleName : null, c = n.getExternalGrammar(s, r);
							if (c) if (l) {
								let t = c.repository[l];
								t && (i = e.getCompiledRuleId(t, n, c.repository));
							} else i = e.getCompiledRuleId(c.repository.$self, n, c.repository);
					}
				} else i = e.getCompiledRuleId(a, n, r);
				if (-1 !== i) {
					const e = n.getRule(i);
					let t = !1;
					if ((e instanceof Dn || e instanceof Fn || e instanceof Un) && e.hasMissingPatterns && 0 === e.patterns.length && (t = !0), t) continue;
					o.push(i);
				}
			}
			return {
				patterns: o,
				hasMissingPatterns: (t ? t.length : 0) !== o.length
			};
		}
	}, Wn = class e {
		source;
		ruleId;
		hasAnchor;
		hasBackReferences;
		_anchorCache;
		constructor(e, t) {
			if (e && "string" == typeof e) {
				const t = e.length;
				let n = 0, r = [], o = !1;
				for (let s = 0; s < t; s++) if ("\\" === e.charAt(s) && s + 1 < t) {
					const t = e.charAt(s + 1);
					"z" === t ? (r.push(e.substring(n, s)), r.push("$(?!\\n)(?<!\\n)"), n = s + 2) : "A" !== t && "G" !== t || (o = !0), s++;
				}
				this.hasAnchor = o, 0 === n ? this.source = e : (r.push(e.substring(n, t)), this.source = r.join(""));
			} else this.hasAnchor = !1, this.source = e;
			this.hasAnchor ? this._anchorCache = this._buildAnchorCache() : this._anchorCache = null, this.ruleId = t, "string" == typeof this.source ? this.hasBackReferences = Mn.test(this.source) : this.hasBackReferences = !1;
		}
		clone() {
			return new e(this.source, this.ruleId);
		}
		setSource(e) {
			this.source !== e && (this.source = e, this.hasAnchor && (this._anchorCache = this._buildAnchorCache()));
		}
		resolveBackReferences(e, t) {
			if ("string" != typeof this.source) throw new Error("This method should only be called if the source is a string");
			let n = t.map((t) => e.substring(t.start, t.end));
			return Tn.lastIndex = 0, this.source.replace(Tn, (e, t) => nn(n[parseInt(t, 10)] || ""));
		}
		_buildAnchorCache() {
			if ("string" != typeof this.source) throw new Error("This method should only be called if the source is a string");
			let e, t, n, r, o = [], s = [], a = [], i = [];
			for (e = 0, t = this.source.length; e < t; e++) n = this.source.charAt(e), o[e] = n, s[e] = n, a[e] = n, i[e] = n, "\\" === n && e + 1 < t && (r = this.source.charAt(e + 1), "A" === r ? (o[e + 1] = "￿", s[e + 1] = "￿", a[e + 1] = "A", i[e + 1] = "A") : "G" === r ? (o[e + 1] = "￿", s[e + 1] = "G", a[e + 1] = "￿", i[e + 1] = "G") : (o[e + 1] = r, s[e + 1] = r, a[e + 1] = r, i[e + 1] = r), e++);
			return {
				A0_G0: o.join(""),
				A0_G1: s.join(""),
				A1_G0: a.join(""),
				A1_G1: i.join("")
			};
		}
		resolveAnchors(e, t) {
			return this.hasAnchor && this._anchorCache && "string" == typeof this.source ? e ? t ? this._anchorCache.A1_G1 : this._anchorCache.A1_G0 : t ? this._anchorCache.A0_G1 : this._anchorCache.A0_G0 : this.source;
		}
	}, zn = class {
		_items;
		_hasAnchors;
		_cached;
		_anchorCache;
		constructor() {
			this._items = [], this._hasAnchors = !1, this._cached = null, this._anchorCache = {
				A0_G0: null,
				A0_G1: null,
				A1_G0: null,
				A1_G1: null
			};
		}
		dispose() {
			this._disposeCaches();
		}
		_disposeCaches() {
			this._cached && (this._cached.dispose(), this._cached = null), this._anchorCache.A0_G0 && (this._anchorCache.A0_G0.dispose(), this._anchorCache.A0_G0 = null), this._anchorCache.A0_G1 && (this._anchorCache.A0_G1.dispose(), this._anchorCache.A0_G1 = null), this._anchorCache.A1_G0 && (this._anchorCache.A1_G0.dispose(), this._anchorCache.A1_G0 = null), this._anchorCache.A1_G1 && (this._anchorCache.A1_G1.dispose(), this._anchorCache.A1_G1 = null);
		}
		push(e) {
			this._items.push(e), this._hasAnchors = this._hasAnchors || e.hasAnchor;
		}
		unshift(e) {
			this._items.unshift(e), this._hasAnchors = this._hasAnchors || e.hasAnchor;
		}
		length() {
			return this._items.length;
		}
		setSource(e, t) {
			this._items[e].source !== t && (this._disposeCaches(), this._items[e].setSource(t));
		}
		compile(e) {
			if (!this._cached) {
				let t = this._items.map((e) => e.source);
				this._cached = new qn(e, t, this._items.map((e) => e.ruleId));
			}
			return this._cached;
		}
		compileAG(e, t, n) {
			return this._hasAnchors ? t ? n ? (this._anchorCache.A1_G1 || (this._anchorCache.A1_G1 = this._resolveAnchors(e, t, n)), this._anchorCache.A1_G1) : (this._anchorCache.A1_G0 || (this._anchorCache.A1_G0 = this._resolveAnchors(e, t, n)), this._anchorCache.A1_G0) : n ? (this._anchorCache.A0_G1 || (this._anchorCache.A0_G1 = this._resolveAnchors(e, t, n)), this._anchorCache.A0_G1) : (this._anchorCache.A0_G0 || (this._anchorCache.A0_G0 = this._resolveAnchors(e, t, n)), this._anchorCache.A0_G0) : this.compile(e);
		}
		_resolveAnchors(e, t, n) {
			return new qn(e, this._items.map((e) => e.resolveAnchors(t, n)), this._items.map((e) => e.ruleId));
		}
	}, qn = class {
		constructor(e, t, n) {
			this.regExps = t, this.rules = n, this.scanner = e.createOnigScanner(t);
		}
		scanner;
		dispose() {
			"function" == typeof this.scanner.dispose && this.scanner.dispose();
		}
		toString() {
			const e = [];
			for (let t = 0, n = this.rules.length; t < n; t++) e.push("   - " + this.rules[t] + ": " + this.regExps[t]);
			return e.join("\n");
		}
		findNextMatchSync(e, t, n) {
			const r = this.scanner.findNextMatchSync(e, t, n);
			return r ? {
				ruleId: this.rules[r.index],
				captureIndices: r.captureIndices
			} : null;
		}
	}, Hn = class {
		constructor(e, t) {
			this.languageId = e, this.tokenType = t;
		}
	}, Vn = class e {
		_defaultAttributes;
		_embeddedLanguagesMatcher;
		constructor(e, t) {
			this._defaultAttributes = new Hn(e, 8), this._embeddedLanguagesMatcher = new Xn(Object.entries(t || {}));
		}
		getDefaultAttributes() {
			return this._defaultAttributes;
		}
		getBasicScopeAttributes(t) {
			return null === t ? e._NULL_SCOPE_METADATA : this._getBasicScopeAttributes.get(t);
		}
		static _NULL_SCOPE_METADATA = new Hn(0, 0);
		_getBasicScopeAttributes = new rn((e) => new Hn(this._scopeToLanguage(e), this._toStandardTokenType(e)));
		_scopeToLanguage(e) {
			return this._embeddedLanguagesMatcher.match(e) || 0;
		}
		_toStandardTokenType(t) {
			const n = t.match(e.STANDARD_TOKEN_TYPE_REGEXP);
			if (!n) return 8;
			switch (n[1]) {
				case "comment": return 1;
				case "string": return 2;
				case "regex": return 3;
				case "meta.embedded": return 0;
			}
			throw new Error("Unexpected match for standard token type!");
		}
		static STANDARD_TOKEN_TYPE_REGEXP = /\b(comment|string|regex|meta\.embedded)\b/;
	}, Xn = class {
		values;
		scopesRegExp;
		constructor(e) {
			if (0 === e.length) this.values = null, this.scopesRegExp = null;
			else {
				this.values = new Map(e);
				const t = e.map(([e, t]) => nn(e));
				t.sort(), t.reverse(), this.scopesRegExp = new RegExp(`^((${t.join(")|(")}))($|\\.)`, "");
			}
		}
		match(e) {
			if (!this.scopesRegExp) return;
			const t = e.match(this.scopesRegExp);
			return t ? this.values.get(t[1]) : void 0;
		}
	}, Kn = class {
		constructor(e, t) {
			this.stack = e, this.stoppedEarly = t;
		}
	};
	function Zn(e, t, n, r, o, s, a, i) {
		const l = t.content.length;
		let c = !1, u = -1;
		if (a) {
			const a = function(e, t, n, r, o, s) {
				let a = o.beginRuleCapturedEOL ? 0 : -1;
				const i = [];
				for (let l = o; l; l = l.pop()) {
					const t = l.getRule(e);
					t instanceof Un && i.push({
						rule: t,
						stack: l
					});
				}
				for (let l = i.pop(); l; l = i.pop()) {
					const { ruleScanner: i, findOptions: c } = Yn(l.rule, e, l.stack.endRule, n, r === a), u = i.findNextMatchSync(t, r, c);
					if (!u) {
						o = l.stack.pop();
						break;
					}
					if (-2 !== u.ruleId) {
						o = l.stack.pop();
						break;
					}
					u.captureIndices && u.captureIndices.length && (s.produce(l.stack, u.captureIndices[0].start), Jn(e, t, n, l.stack, s, l.rule.whileCaptures, u.captureIndices), s.produce(l.stack, u.captureIndices[0].end), a = u.captureIndices[0].end, u.captureIndices[0].end > r && (r = u.captureIndices[0].end, n = !1));
				}
				return {
					stack: o,
					linePos: r,
					anchorPosition: a,
					isFirstLine: n
				};
			}(e, t, n, r, o, s);
			o = a.stack, r = a.linePos, n = a.isFirstLine, u = a.anchorPosition;
		}
		const h = Date.now();
		for (; !c;) {
			if (0 !== i && Date.now() - h > i) return new Kn(o, !0);
			p();
		}
		return new Kn(o, !1);
		function p() {
			const a = function(e, t, n, r, o, s) {
				const a = function(e, t, n, r, o, s) {
					const { ruleScanner: a, findOptions: i } = Qn(o.getRule(e), e, o.endRule, n, r === s), l = a.findNextMatchSync(t, r, i);
					return l ? {
						captureIndices: l.captureIndices,
						matchedRuleId: l.ruleId
					} : null;
				}(e, t, n, r, o, s), i = e.getInjections();
				if (0 === i.length) return a;
				const l = function(e, t, n, r, o, s, a) {
					let i, l = Number.MAX_VALUE, c = null, u = 0;
					const h = s.contentNameScopesList.getScopeNames();
					for (let p = 0, d = e.length; p < d; p++) {
						const s = e[p];
						if (!s.matcher(h)) continue;
						const { ruleScanner: d, findOptions: g } = Qn(t.getRule(s.ruleId), t, null, r, o === a), f = d.findNextMatchSync(n, o, g);
						if (!f) continue;
						const m = f.captureIndices[0].start;
						if (!(m >= l) && (l = m, c = f.captureIndices, i = f.ruleId, u = s.priority, l === o)) break;
					}
					return c ? {
						priorityMatch: -1 === u,
						captureIndices: c,
						matchedRuleId: i
					} : null;
				}(i, e, t, n, r, o, s);
				if (!l) return a;
				if (!a) return l;
				const c = a.captureIndices[0].start, u = l.captureIndices[0].start;
				return u < c || l.priorityMatch && u === c ? l : a;
			}(e, t, n, r, o, u);
			if (!a) return s.produce(o, l), void (c = !0);
			const i = a.captureIndices, h = a.matchedRuleId, p = !!(i && i.length > 0) && i[0].end > r;
			if (-1 === h) {
				const a = o.getRule(e);
				s.produce(o, i[0].start), o = o.withContentNameScopesList(o.nameScopesList), Jn(e, t, n, o, s, a.endCaptures, i), s.produce(o, i[0].end);
				const h = o;
				if (o = o.parent, u = h.getAnchorPos(), !p && h.getEnterPos() === r) return o = h, s.produce(o, l), void (c = !0);
			} else {
				const a = e.getRule(h);
				s.produce(o, i[0].start);
				const d = o, g = a.getName(t.content, i), f = o.contentNameScopesList.pushAttributed(g, e);
				if (o = o.push(h, r, u, i[0].end === l, null, f, f), a instanceof Fn) {
					const r = a;
					Jn(e, t, n, o, s, r.beginCaptures, i), s.produce(o, i[0].end), u = i[0].end;
					const h = r.getContentName(t.content, i), g = f.pushAttributed(h, e);
					if (o = o.withContentNameScopesList(g), r.endHasBackReferences && (o = o.withEndRule(r.getEndWithResolvedBackReferences(t.content, i))), !p && d.hasSameRuleAs(o)) return o = o.pop(), s.produce(o, l), void (c = !0);
				} else if (a instanceof Un) {
					const r = a;
					Jn(e, t, n, o, s, r.beginCaptures, i), s.produce(o, i[0].end), u = i[0].end;
					const h = r.getContentName(t.content, i), g = f.pushAttributed(h, e);
					if (o = o.withContentNameScopesList(g), r.whileHasBackReferences && (o = o.withEndRule(r.getWhileWithResolvedBackReferences(t.content, i))), !p && d.hasSameRuleAs(o)) return o = o.pop(), s.produce(o, l), void (c = !0);
				} else if (Jn(e, t, n, o, s, a.captures, i), s.produce(o, i[0].end), o = o.pop(), !p) return o = o.safePop(), s.produce(o, l), void (c = !0);
			}
			i[0].end > r && (r = i[0].end, n = !1);
		}
	}
	function Qn(e, t, n, r, o) {
		return {
			ruleScanner: e.compileAG(t, n, r, o),
			findOptions: 0
		};
	}
	function Yn(e, t, n, r, o) {
		return {
			ruleScanner: e.compileWhileAG(t, n, r, o),
			findOptions: 0
		};
	}
	function Jn(e, t, n, r, o, s, a) {
		if (0 === s.length) return;
		const i = t.content, l = Math.min(s.length, a.length), c = [], u = a[0].end;
		for (let h = 0; h < l; h++) {
			const t = s[h];
			if (null === t) continue;
			const l = a[h];
			if (0 === l.length) continue;
			if (l.start > u) break;
			for (; c.length > 0 && c[c.length - 1].endPos <= l.start;) o.produceFromScopes(c[c.length - 1].scopes, c[c.length - 1].endPos), c.pop();
			if (c.length > 0 ? o.produceFromScopes(c[c.length - 1].scopes, l.start) : o.produce(r, l.start), t.retokenizeCapturedWithRuleId) {
				const s = t.getName(i, a), c = r.contentNameScopesList.pushAttributed(s, e), u = t.getContentName(i, a), h = c.pushAttributed(u, e), p = r.push(t.retokenizeCapturedWithRuleId, l.start, -1, !1, null, c, h), d = e.createOnigString(i.substring(0, l.end));
				Zn(e, d, n && 0 === l.start, l.start, p, o, !1, 0), wn(d);
				continue;
			}
			const p = t.getName(i, a);
			if (null !== p) {
				const t = (c.length > 0 ? c[c.length - 1].scopes : r.contentNameScopesList).pushAttributed(p, e);
				c.push(new er(t, l.end));
			}
		}
		for (; c.length > 0;) o.produceFromScopes(c[c.length - 1].scopes, c[c.length - 1].endPos), c.pop();
	}
	var er = class {
		scopes;
		endPos;
		constructor(e, t) {
			this.scopes = e, this.endPos = t;
		}
	};
	function tr(e, t, n, r, o) {
		const s = yn(t, nr), a = jn.getCompiledRuleId(n, r, o.repository);
		for (const i of s) e.push({
			debugSelector: t,
			matcher: i.matcher,
			ruleId: a,
			grammar: o,
			priority: i.priority
		});
	}
	function nr(e, t) {
		if (t.length < e.length) return !1;
		let n = 0;
		return e.every((e) => {
			for (let r = n; r < t.length; r++) if (rr(t[r], e)) return n = r + 1, !0;
			return !1;
		});
	}
	function rr(e, t) {
		if (!e) return !1;
		if (e === t) return !0;
		const n = t.length;
		return e.length > n && e.substr(0, n) === t && "." === e[n];
	}
	var or = class {
		constructor(e, t, n, r, o, s, a, i) {
			if (this._rootScopeName = e, this.balancedBracketSelectors = s, this._onigLib = i, this._basicScopeAttributesProvider = new Vn(n, r), this._rootId = -1, this._lastRuleId = 0, this._ruleId2desc = [null], this._includedGrammars = {}, this._grammarRepository = a, this._grammar = sr(t, null), this._injections = null, this._tokenTypeMatchers = [], o) for (const l of Object.keys(o)) {
				const e = yn(l, nr);
				for (const t of e) this._tokenTypeMatchers.push({
					matcher: t.matcher,
					type: o[l]
				});
			}
		}
		_rootId;
		_lastRuleId;
		_ruleId2desc;
		_includedGrammars;
		_grammarRepository;
		_grammar;
		_injections;
		_basicScopeAttributesProvider;
		_tokenTypeMatchers;
		get themeProvider() {
			return this._grammarRepository;
		}
		dispose() {
			for (const e of this._ruleId2desc) e && e.dispose();
		}
		createOnigScanner(e) {
			return this._onigLib.createOnigScanner(e);
		}
		createOnigString(e) {
			return this._onigLib.createOnigString(e);
		}
		getMetadataForScope(e) {
			return this._basicScopeAttributesProvider.getBasicScopeAttributes(e);
		}
		_collectInjections() {
			const e = (e) => e === this._rootScopeName ? this._grammar : this.getExternalGrammar(e), t = [], n = this._rootScopeName, r = e(n);
			if (r) {
				const e = r.injections;
				if (e) for (let n in e) tr(t, n, e[n], this, r);
				const o = this._grammarRepository.injections(n);
				o && o.forEach((e) => {
					const n = this.getExternalGrammar(e);
					if (n) {
						const e = n.injectionSelector;
						e && tr(t, e, n, this, n);
					}
				});
			}
			return t.sort((e, t) => e.priority - t.priority), t;
		}
		getInjections() {
			return null === this._injections && (this._injections = this._collectInjections()), this._injections;
		}
		registerRule(e) {
			const t = ++this._lastRuleId, n = e(t);
			return this._ruleId2desc[t] = n, n;
		}
		getRule(e) {
			return this._ruleId2desc[e];
		}
		getExternalGrammar(e, t) {
			if (this._includedGrammars[e]) return this._includedGrammars[e];
			if (this._grammarRepository) {
				const n = this._grammarRepository.lookup(e);
				if (n) return this._includedGrammars[e] = sr(n, t && t.$base), this._includedGrammars[e];
			}
		}
		tokenizeLine(e, t, n = 0) {
			const r = this._tokenize(e, t, !1, n);
			return {
				tokens: r.lineTokens.getResult(r.ruleStack, r.lineLength),
				ruleStack: r.ruleStack,
				stoppedEarly: r.stoppedEarly
			};
		}
		tokenizeLine2(e, t, n = 0) {
			const r = this._tokenize(e, t, !0, n);
			return {
				tokens: r.lineTokens.getBinaryResult(r.ruleStack, r.lineLength),
				ruleStack: r.ruleStack,
				stoppedEarly: r.stoppedEarly
			};
		}
		_tokenize(e, t, n, r) {
			let o;
			if (-1 === this._rootId && (this._rootId = jn.getCompiledRuleId(this._grammar.repository.$self, this, this._grammar.repository), this.getInjections()), t && t !== ir.NULL) o = !1, t.reset();
			else {
				o = !0;
				const e = this._basicScopeAttributesProvider.getDefaultAttributes(), n = this.themeProvider.getDefaults(), r = fn.set(0, e.languageId, e.tokenType, null, n.fontStyle, n.foregroundId, n.backgroundId), s = this.getRule(this._rootId).getName(null, null);
				let a;
				a = s ? ar.createRootAndLookUpScopeName(s, r, this) : ar.createRoot("unknown", r), t = new ir(null, this._rootId, -1, -1, !1, null, a, a);
			}
			e += "\n";
			const s = this.createOnigString(e), a = s.content.length, i = new cr(n, e, this._tokenTypeMatchers, this.balancedBracketSelectors), l = Zn(this, s, o, 0, t, i, !0, r);
			return wn(s), {
				lineLength: a,
				lineTokens: i,
				ruleStack: l.stack,
				stoppedEarly: l.stoppedEarly
			};
		}
	};
	function sr(e, t) {
		return (e = Xt(e)).repository = e.repository || {}, e.repository.$self = {
			$vscodeTextmateLocation: e.$vscodeTextmateLocation,
			patterns: e.patterns,
			name: e.scopeName
		}, e.repository.$base = t || e.repository.$self, e;
	}
	var ar = class e {
		constructor(e, t, n) {
			this.parent = e, this.scopePath = t, this.tokenAttributes = n;
		}
		static fromExtension(t, n) {
			let r = t, o = t?.scopePath ?? null;
			for (const s of n) o = sn.push(o, s.scopeNames), r = new e(r, o, s.encodedTokenAttributes);
			return r;
		}
		static createRoot(t, n) {
			return new e(null, new sn(null, t), n);
		}
		static createRootAndLookUpScopeName(t, n, r) {
			const o = r.getMetadataForScope(t), s = new sn(null, t), a = r.themeProvider.themeMatch(s), i = e.mergeAttributes(n, o, a);
			return new e(null, s, i);
		}
		get scopeName() {
			return this.scopePath.scopeName;
		}
		toString() {
			return this.getScopeNames().join(" ");
		}
		equals(t) {
			return e.equals(this, t);
		}
		static equals(e, t) {
			for (;;) {
				if (e === t) return !0;
				if (!e && !t) return !0;
				if (!e || !t) return !1;
				if (e.scopeName !== t.scopeName || e.tokenAttributes !== t.tokenAttributes) return !1;
				e = e.parent, t = t.parent;
			}
		}
		static mergeAttributes(e, t, n) {
			let r = -1, o = 0, s = 0;
			return null !== n && (r = n.fontStyle, o = n.foregroundId, s = n.backgroundId), fn.set(e, t.languageId, t.tokenType, null, r, o, s);
		}
		pushAttributed(t, n) {
			if (null === t) return this;
			if (-1 === t.indexOf(" ")) return e._pushAttributed(this, t, n);
			const r = t.split(/ /g);
			let o = this;
			for (const s of r) o = e._pushAttributed(o, s, n);
			return o;
		}
		static _pushAttributed(t, n, r) {
			const o = r.getMetadataForScope(n), s = t.scopePath.push(n), a = r.themeProvider.themeMatch(s), i = e.mergeAttributes(t.tokenAttributes, o, a);
			return new e(t, s, i);
		}
		getScopeNames() {
			return this.scopePath.getSegments();
		}
		getExtensionIfDefined(e) {
			const t = [];
			let n = this;
			for (; n && n !== e;) t.push({
				encodedTokenAttributes: n.tokenAttributes,
				scopeNames: n.scopePath.getExtensionIfDefined(n.parent?.scopePath ?? null)
			}), n = n.parent;
			return n === e ? t.reverse() : void 0;
		}
	}, ir = class e {
		constructor(e, t, n, r, o, s, a, i) {
			this.parent = e, this.ruleId = t, this.beginRuleCapturedEOL = o, this.endRule = s, this.nameScopesList = a, this.contentNameScopesList = i, this.depth = this.parent ? this.parent.depth + 1 : 1, this._enterPos = n, this._anchorPos = r;
		}
		_stackElementBrand = void 0;
		static NULL = new e(null, 0, 0, 0, !1, null, null, null);
		_enterPos;
		_anchorPos;
		depth;
		equals(t) {
			return null !== t && e._equals(this, t);
		}
		static _equals(e, t) {
			return e === t || !!this._structuralEquals(e, t) && ar.equals(e.contentNameScopesList, t.contentNameScopesList);
		}
		static _structuralEquals(e, t) {
			for (;;) {
				if (e === t) return !0;
				if (!e && !t) return !0;
				if (!e || !t) return !1;
				if (e.depth !== t.depth || e.ruleId !== t.ruleId || e.endRule !== t.endRule) return !1;
				e = e.parent, t = t.parent;
			}
		}
		clone() {
			return this;
		}
		static _reset(e) {
			for (; e;) e._enterPos = -1, e._anchorPos = -1, e = e.parent;
		}
		reset() {
			e._reset(this);
		}
		pop() {
			return this.parent;
		}
		safePop() {
			return this.parent ? this.parent : this;
		}
		push(t, n, r, o, s, a, i) {
			return new e(this, t, n, r, o, s, a, i);
		}
		getEnterPos() {
			return this._enterPos;
		}
		getAnchorPos() {
			return this._anchorPos;
		}
		getRule(e) {
			return e.getRule(this.ruleId);
		}
		toString() {
			const e = [];
			return this._writeString(e, 0), "[" + e.join(",") + "]";
		}
		_writeString(e, t) {
			return this.parent && (t = this.parent._writeString(e, t)), e[t++] = `(${this.ruleId}, ${this.nameScopesList?.toString()}, ${this.contentNameScopesList?.toString()})`, t;
		}
		withContentNameScopesList(e) {
			return this.contentNameScopesList === e ? this : this.parent.push(this.ruleId, this._enterPos, this._anchorPos, this.beginRuleCapturedEOL, this.endRule, this.nameScopesList, e);
		}
		withEndRule(t) {
			return this.endRule === t ? this : new e(this.parent, this.ruleId, this._enterPos, this._anchorPos, this.beginRuleCapturedEOL, t, this.nameScopesList, this.contentNameScopesList);
		}
		hasSameRuleAs(e) {
			let t = this;
			for (; t && t._enterPos === e._enterPos;) {
				if (t.ruleId === e.ruleId) return !0;
				t = t.parent;
			}
			return !1;
		}
		toStateStackFrame() {
			return {
				ruleId: this.ruleId,
				beginRuleCapturedEOL: this.beginRuleCapturedEOL,
				endRule: this.endRule,
				nameScopesList: this.nameScopesList?.getExtensionIfDefined(this.parent?.nameScopesList ?? null) ?? [],
				contentNameScopesList: this.contentNameScopesList?.getExtensionIfDefined(this.nameScopesList) ?? []
			};
		}
		static pushFrame(t, n) {
			const r = ar.fromExtension(t?.nameScopesList ?? null, n.nameScopesList);
			return new e(t, n.ruleId, n.enterPos ?? -1, n.anchorPos ?? -1, n.beginRuleCapturedEOL, n.endRule, r, ar.fromExtension(r, n.contentNameScopesList));
		}
	}, lr = class {
		balancedBracketScopes;
		unbalancedBracketScopes;
		allowAny = !1;
		constructor(e, t) {
			this.balancedBracketScopes = e.flatMap((e) => "*" === e ? (this.allowAny = !0, []) : yn(e, nr).map((e) => e.matcher)), this.unbalancedBracketScopes = t.flatMap((e) => yn(e, nr).map((e) => e.matcher));
		}
		get matchesAlways() {
			return this.allowAny && 0 === this.unbalancedBracketScopes.length;
		}
		get matchesNever() {
			return 0 === this.balancedBracketScopes.length && !this.allowAny;
		}
		match(e) {
			for (const t of this.unbalancedBracketScopes) if (t(e)) return !1;
			for (const t of this.balancedBracketScopes) if (t(e)) return !0;
			return this.allowAny;
		}
	}, cr = class {
		constructor(e, t, n, r) {
			this.balancedBracketSelectors = r, this._emitBinaryTokens = e, this._tokenTypeOverrides = n, this._lineText = null, this._tokens = [], this._binaryTokens = [], this._lastTokenEndIndex = 0;
		}
		_emitBinaryTokens;
		_lineText;
		_tokens;
		_binaryTokens;
		_lastTokenEndIndex;
		_tokenTypeOverrides;
		produce(e, t) {
			this.produceFromScopes(e.contentNameScopesList, t);
		}
		produceFromScopes(e, t) {
			if (this._lastTokenEndIndex >= t) return;
			if (this._emitBinaryTokens) {
				let n = e?.tokenAttributes ?? 0, r = !1;
				if (this.balancedBracketSelectors?.matchesAlways && (r = !0), this._tokenTypeOverrides.length > 0 || this.balancedBracketSelectors && !this.balancedBracketSelectors.matchesAlways && !this.balancedBracketSelectors.matchesNever) {
					const t = e?.getScopeNames() ?? [];
					for (const e of this._tokenTypeOverrides) e.matcher(t) && (n = fn.set(n, 0, mn(e.type), null, -1, 0, 0));
					this.balancedBracketSelectors && (r = this.balancedBracketSelectors.match(t));
				}
				r && (n = fn.set(n, 0, 8, r, -1, 0, 0)), this._binaryTokens.length > 0 && this._binaryTokens[this._binaryTokens.length - 1] === n ? this._lastTokenEndIndex = t : (this._binaryTokens.push(this._lastTokenEndIndex), this._binaryTokens.push(n), this._lastTokenEndIndex = t);
				return;
			}
			const n = e?.getScopeNames() ?? [];
			this._tokens.push({
				startIndex: this._lastTokenEndIndex,
				endIndex: t,
				scopes: n
			}), this._lastTokenEndIndex = t;
		}
		getResult(e, t) {
			return this._tokens.length > 0 && this._tokens[this._tokens.length - 1].startIndex === t - 1 && this._tokens.pop(), 0 === this._tokens.length && (this._lastTokenEndIndex = -1, this.produce(e, t), this._tokens[this._tokens.length - 1].startIndex = 0), this._tokens;
		}
		getBinaryResult(e, t) {
			this._binaryTokens.length > 0 && this._binaryTokens[this._binaryTokens.length - 2] === t - 1 && (this._binaryTokens.pop(), this._binaryTokens.pop()), 0 === this._binaryTokens.length && (this._lastTokenEndIndex = -1, this.produce(e, t), this._binaryTokens[this._binaryTokens.length - 2] = 0);
			const n = new Uint32Array(this._binaryTokens.length);
			for (let r = 0, o = this._binaryTokens.length; r < o; r++) n[r] = this._binaryTokens[r];
			return n;
		}
	}, ur = class {
		constructor(e, t) {
			this._onigLib = t, this._theme = e;
		}
		_grammars = /* @__PURE__ */ new Map();
		_rawGrammars = /* @__PURE__ */ new Map();
		_injectionGrammars = /* @__PURE__ */ new Map();
		_theme;
		dispose() {
			for (const e of this._grammars.values()) e.dispose();
		}
		setTheme(e) {
			this._theme = e;
		}
		getColorMap() {
			return this._theme.getColorMap();
		}
		addGrammar(e, t) {
			this._rawGrammars.set(e.scopeName, e), t && this._injectionGrammars.set(e.scopeName, t);
		}
		lookup(e) {
			return this._rawGrammars.get(e);
		}
		injections(e) {
			return this._injectionGrammars.get(e);
		}
		getDefaults() {
			return this._theme.getDefaults();
		}
		themeMatch(e) {
			return this._theme.match(e);
		}
		grammarForScopeName(e, t, n, r, o) {
			if (!this._grammars.has(e)) {
				let s = this._rawGrammars.get(e);
				if (!s) return null;
				this._grammars.set(e, function(e, t, n, r, o, s, a, i) {
					return new or(e, t, n, r, o, s, a, i);
				}(e, s, t, n, r, o, this, this._onigLib));
			}
			return this._grammars.get(e);
		}
	}, hr = class {
		_options;
		_syncRegistry;
		_ensureGrammarCache;
		constructor(e) {
			this._options = e, this._syncRegistry = new ur(on.createFromRawTheme(e.theme, e.colorMap), e.onigLib), this._ensureGrammarCache = /* @__PURE__ */ new Map();
		}
		dispose() {
			this._syncRegistry.dispose();
		}
		setTheme(e, t) {
			this._syncRegistry.setTheme(on.createFromRawTheme(e, t));
		}
		getColorMap() {
			return this._syncRegistry.getColorMap();
		}
		loadGrammarWithEmbeddedLanguages(e, t, n) {
			return this.loadGrammarWithConfiguration(e, t, { embeddedLanguages: n });
		}
		loadGrammarWithConfiguration(e, t, n) {
			return this._loadGrammar(e, t, n.embeddedLanguages, n.tokenTypes, new lr(n.balancedBracketSelectors || [], n.unbalancedBracketSelectors || []));
		}
		loadGrammar(e) {
			return this._loadGrammar(e, 0, null, null, null);
		}
		_loadGrammar(e, t, n, r, o) {
			const s = new Sn(this._syncRegistry, e);
			for (; s.Q.length > 0;) s.Q.map((e) => this._loadSingleGrammar(e.scopeName)), s.processQueue();
			return this._grammarForScopeName(e, t, n, r, o);
		}
		_loadSingleGrammar(e) {
			this._ensureGrammarCache.has(e) || (this._doLoadSingleGrammar(e), this._ensureGrammarCache.set(e, !0));
		}
		_doLoadSingleGrammar(e) {
			const t = this._options.loadGrammar(e);
			if (t) {
				const n = "function" == typeof this._options.getInjections ? this._options.getInjections(e) : void 0;
				this._syncRegistry.addGrammar(t, n);
			}
		}
		addGrammar(e, t = [], n = 0, r = null) {
			return this._syncRegistry.addGrammar(e, t), this._grammarForScopeName(e.scopeName, n, r);
		}
		_grammarForScopeName(e, t = 0, n = null, r = null, o = null) {
			return this._syncRegistry.grammarForScopeName(e, t, n, r, o);
		}
	}, pr = ir.NULL;
	const dr = [
		"area",
		"base",
		"basefont",
		"bgsound",
		"br",
		"col",
		"command",
		"embed",
		"frame",
		"hr",
		"image",
		"img",
		"input",
		"keygen",
		"link",
		"meta",
		"param",
		"source",
		"track",
		"wbr"
	];
	var gr = class {
		constructor(e, t, n) {
			this.normal = t, this.property = e, n && (this.space = n);
		}
	};
	function fr(e, t) {
		const n = {}, r = {};
		for (const o of e) Object.assign(n, o.property), Object.assign(r, o.normal);
		return new gr(n, r, t);
	}
	function mr(e) {
		return e.toLowerCase();
	}
	gr.prototype.normal = {}, gr.prototype.property = {}, gr.prototype.space = void 0;
	var yr = class {
		constructor(e, t) {
			this.attribute = t, this.property = e;
		}
	};
	yr.prototype.attribute = "", yr.prototype.booleanish = !1, yr.prototype.boolean = !1, yr.prototype.commaOrSpaceSeparated = !1, yr.prototype.commaSeparated = !1, yr.prototype.defined = !1, yr.prototype.mustUseProperty = !1, yr.prototype.number = !1, yr.prototype.overloadedBoolean = !1, yr.prototype.property = "", yr.prototype.spaceSeparated = !1, yr.prototype.space = void 0;
	var br = t({
		boolean: () => kr,
		booleanish: () => _r,
		commaOrSpaceSeparated: () => Ar,
		commaSeparated: () => xr,
		number: () => Sr,
		overloadedBoolean: () => Cr,
		spaceSeparated: () => vr
	});
	let wr = 0;
	const kr = Er(), _r = Er(), Cr = Er(), Sr = Er(), vr = Er(), xr = Er(), Ar = Er();
	function Er() {
		return 2 ** ++wr;
	}
	const Nr = Object.keys(br);
	var Ir = class extends yr {
		constructor(e, t, n, r) {
			let o = -1;
			if (super(e, t), Pr(this, "space", r), "number" == typeof n) for (; ++o < Nr.length;) {
				const e = Nr[o];
				Pr(this, Nr[o], (n & br[e]) === br[e]);
			}
		}
	};
	function Pr(e, t, n) {
		n && (e[t] = n);
	}
	function Lr(e) {
		const t = {}, n = {};
		for (const [r, o] of Object.entries(e.properties)) {
			const s = new Ir(r, e.transform(e.attributes || {}, r), o, e.space);
			e.mustUseProperty && e.mustUseProperty.includes(r) && (s.mustUseProperty = !0), t[r] = s, n[mr(r)] = r, n[mr(s.attribute)] = r;
		}
		return new gr(t, n, e.space);
	}
	Ir.prototype.defined = !0;
	const $r = Lr({
		properties: {
			ariaActiveDescendant: null,
			ariaAtomic: _r,
			ariaAutoComplete: null,
			ariaBusy: _r,
			ariaChecked: _r,
			ariaColCount: Sr,
			ariaColIndex: Sr,
			ariaColSpan: Sr,
			ariaControls: vr,
			ariaCurrent: null,
			ariaDescribedBy: vr,
			ariaDetails: null,
			ariaDisabled: _r,
			ariaDropEffect: vr,
			ariaErrorMessage: null,
			ariaExpanded: _r,
			ariaFlowTo: vr,
			ariaGrabbed: _r,
			ariaHasPopup: null,
			ariaHidden: _r,
			ariaInvalid: null,
			ariaKeyShortcuts: null,
			ariaLabel: null,
			ariaLabelledBy: vr,
			ariaLevel: Sr,
			ariaLive: null,
			ariaModal: _r,
			ariaMultiLine: _r,
			ariaMultiSelectable: _r,
			ariaOrientation: null,
			ariaOwns: vr,
			ariaPlaceholder: null,
			ariaPosInSet: Sr,
			ariaPressed: _r,
			ariaReadOnly: _r,
			ariaRelevant: null,
			ariaRequired: _r,
			ariaRoleDescription: vr,
			ariaRowCount: Sr,
			ariaRowIndex: Sr,
			ariaRowSpan: Sr,
			ariaSelected: _r,
			ariaSetSize: Sr,
			ariaSort: null,
			ariaValueMax: Sr,
			ariaValueMin: Sr,
			ariaValueNow: Sr,
			ariaValueText: null,
			role: null
		},
		transform: (e, t) => "role" === t ? t : "aria-" + t.slice(4).toLowerCase()
	});
	function Rr(e, t) {
		return t in e ? e[t] : t;
	}
	function Mr(e, t) {
		return Rr(e, t.toLowerCase());
	}
	const Tr = Lr({
		attributes: {
			acceptcharset: "accept-charset",
			classname: "class",
			htmlfor: "for",
			httpequiv: "http-equiv"
		},
		mustUseProperty: [
			"checked",
			"multiple",
			"muted",
			"selected"
		],
		properties: {
			abbr: null,
			accept: xr,
			acceptCharset: vr,
			accessKey: vr,
			action: null,
			allow: null,
			allowFullScreen: kr,
			allowPaymentRequest: kr,
			allowUserMedia: kr,
			alt: null,
			as: null,
			async: kr,
			autoCapitalize: null,
			autoComplete: vr,
			autoFocus: kr,
			autoPlay: kr,
			blocking: vr,
			capture: null,
			charSet: null,
			checked: kr,
			cite: null,
			className: vr,
			cols: Sr,
			colSpan: null,
			content: null,
			contentEditable: _r,
			controls: kr,
			controlsList: vr,
			coords: Sr | xr,
			crossOrigin: null,
			data: null,
			dateTime: null,
			decoding: null,
			default: kr,
			defer: kr,
			dir: null,
			dirName: null,
			disabled: kr,
			download: Cr,
			draggable: _r,
			encType: null,
			enterKeyHint: null,
			fetchPriority: null,
			form: null,
			formAction: null,
			formEncType: null,
			formMethod: null,
			formNoValidate: kr,
			formTarget: null,
			headers: vr,
			height: Sr,
			hidden: kr,
			high: Sr,
			href: null,
			hrefLang: null,
			htmlFor: vr,
			httpEquiv: vr,
			id: null,
			imageSizes: null,
			imageSrcSet: null,
			inert: kr,
			inputMode: null,
			integrity: null,
			is: null,
			isMap: kr,
			itemId: null,
			itemProp: vr,
			itemRef: vr,
			itemScope: kr,
			itemType: vr,
			kind: null,
			label: null,
			lang: null,
			language: null,
			list: null,
			loading: null,
			loop: kr,
			low: Sr,
			manifest: null,
			max: null,
			maxLength: Sr,
			media: null,
			method: null,
			min: null,
			minLength: Sr,
			multiple: kr,
			muted: kr,
			name: null,
			nonce: null,
			noModule: kr,
			noValidate: kr,
			onAbort: null,
			onAfterPrint: null,
			onAuxClick: null,
			onBeforeMatch: null,
			onBeforePrint: null,
			onBeforeToggle: null,
			onBeforeUnload: null,
			onBlur: null,
			onCancel: null,
			onCanPlay: null,
			onCanPlayThrough: null,
			onChange: null,
			onClick: null,
			onClose: null,
			onContextLost: null,
			onContextMenu: null,
			onContextRestored: null,
			onCopy: null,
			onCueChange: null,
			onCut: null,
			onDblClick: null,
			onDrag: null,
			onDragEnd: null,
			onDragEnter: null,
			onDragExit: null,
			onDragLeave: null,
			onDragOver: null,
			onDragStart: null,
			onDrop: null,
			onDurationChange: null,
			onEmptied: null,
			onEnded: null,
			onError: null,
			onFocus: null,
			onFormData: null,
			onHashChange: null,
			onInput: null,
			onInvalid: null,
			onKeyDown: null,
			onKeyPress: null,
			onKeyUp: null,
			onLanguageChange: null,
			onLoad: null,
			onLoadedData: null,
			onLoadedMetadata: null,
			onLoadEnd: null,
			onLoadStart: null,
			onMessage: null,
			onMessageError: null,
			onMouseDown: null,
			onMouseEnter: null,
			onMouseLeave: null,
			onMouseMove: null,
			onMouseOut: null,
			onMouseOver: null,
			onMouseUp: null,
			onOffline: null,
			onOnline: null,
			onPageHide: null,
			onPageShow: null,
			onPaste: null,
			onPause: null,
			onPlay: null,
			onPlaying: null,
			onPopState: null,
			onProgress: null,
			onRateChange: null,
			onRejectionHandled: null,
			onReset: null,
			onResize: null,
			onScroll: null,
			onScrollEnd: null,
			onSecurityPolicyViolation: null,
			onSeeked: null,
			onSeeking: null,
			onSelect: null,
			onSlotChange: null,
			onStalled: null,
			onStorage: null,
			onSubmit: null,
			onSuspend: null,
			onTimeUpdate: null,
			onToggle: null,
			onUnhandledRejection: null,
			onUnload: null,
			onVolumeChange: null,
			onWaiting: null,
			onWheel: null,
			open: kr,
			optimum: Sr,
			pattern: null,
			ping: vr,
			placeholder: null,
			playsInline: kr,
			popover: null,
			popoverTarget: null,
			popoverTargetAction: null,
			poster: null,
			preload: null,
			readOnly: kr,
			referrerPolicy: null,
			rel: vr,
			required: kr,
			reversed: kr,
			rows: Sr,
			rowSpan: Sr,
			sandbox: vr,
			scope: null,
			scoped: kr,
			seamless: kr,
			selected: kr,
			shadowRootClonable: kr,
			shadowRootDelegatesFocus: kr,
			shadowRootMode: null,
			shape: null,
			size: Sr,
			sizes: null,
			slot: null,
			span: Sr,
			spellCheck: _r,
			src: null,
			srcDoc: null,
			srcLang: null,
			srcSet: null,
			start: Sr,
			step: null,
			style: null,
			tabIndex: Sr,
			target: null,
			title: null,
			translate: null,
			type: null,
			typeMustMatch: kr,
			useMap: null,
			value: _r,
			width: Sr,
			wrap: null,
			writingSuggestions: null,
			align: null,
			aLink: null,
			archive: vr,
			axis: null,
			background: null,
			bgColor: null,
			border: Sr,
			borderColor: null,
			bottomMargin: Sr,
			cellPadding: null,
			cellSpacing: null,
			char: null,
			charOff: null,
			classId: null,
			clear: null,
			code: null,
			codeBase: null,
			codeType: null,
			color: null,
			compact: kr,
			declare: kr,
			event: null,
			face: null,
			frame: null,
			frameBorder: null,
			hSpace: Sr,
			leftMargin: Sr,
			link: null,
			longDesc: null,
			lowSrc: null,
			marginHeight: Sr,
			marginWidth: Sr,
			noResize: kr,
			noHref: kr,
			noShade: kr,
			noWrap: kr,
			object: null,
			profile: null,
			prompt: null,
			rev: null,
			rightMargin: Sr,
			rules: null,
			scheme: null,
			scrolling: _r,
			standby: null,
			summary: null,
			text: null,
			topMargin: Sr,
			valueType: null,
			version: null,
			vAlign: null,
			vLink: null,
			vSpace: Sr,
			allowTransparency: null,
			autoCorrect: null,
			autoSave: null,
			disablePictureInPicture: kr,
			disableRemotePlayback: kr,
			prefix: null,
			property: null,
			results: Sr,
			security: null,
			unselectable: null
		},
		space: "html",
		transform: Mr
	}), Or = Lr({
		attributes: {
			accentHeight: "accent-height",
			alignmentBaseline: "alignment-baseline",
			arabicForm: "arabic-form",
			baselineShift: "baseline-shift",
			capHeight: "cap-height",
			className: "class",
			clipPath: "clip-path",
			clipRule: "clip-rule",
			colorInterpolation: "color-interpolation",
			colorInterpolationFilters: "color-interpolation-filters",
			colorProfile: "color-profile",
			colorRendering: "color-rendering",
			crossOrigin: "crossorigin",
			dataType: "datatype",
			dominantBaseline: "dominant-baseline",
			enableBackground: "enable-background",
			fillOpacity: "fill-opacity",
			fillRule: "fill-rule",
			floodColor: "flood-color",
			floodOpacity: "flood-opacity",
			fontFamily: "font-family",
			fontSize: "font-size",
			fontSizeAdjust: "font-size-adjust",
			fontStretch: "font-stretch",
			fontStyle: "font-style",
			fontVariant: "font-variant",
			fontWeight: "font-weight",
			glyphName: "glyph-name",
			glyphOrientationHorizontal: "glyph-orientation-horizontal",
			glyphOrientationVertical: "glyph-orientation-vertical",
			hrefLang: "hreflang",
			horizAdvX: "horiz-adv-x",
			horizOriginX: "horiz-origin-x",
			horizOriginY: "horiz-origin-y",
			imageRendering: "image-rendering",
			letterSpacing: "letter-spacing",
			lightingColor: "lighting-color",
			markerEnd: "marker-end",
			markerMid: "marker-mid",
			markerStart: "marker-start",
			navDown: "nav-down",
			navDownLeft: "nav-down-left",
			navDownRight: "nav-down-right",
			navLeft: "nav-left",
			navNext: "nav-next",
			navPrev: "nav-prev",
			navRight: "nav-right",
			navUp: "nav-up",
			navUpLeft: "nav-up-left",
			navUpRight: "nav-up-right",
			onAbort: "onabort",
			onActivate: "onactivate",
			onAfterPrint: "onafterprint",
			onBeforePrint: "onbeforeprint",
			onBegin: "onbegin",
			onCancel: "oncancel",
			onCanPlay: "oncanplay",
			onCanPlayThrough: "oncanplaythrough",
			onChange: "onchange",
			onClick: "onclick",
			onClose: "onclose",
			onCopy: "oncopy",
			onCueChange: "oncuechange",
			onCut: "oncut",
			onDblClick: "ondblclick",
			onDrag: "ondrag",
			onDragEnd: "ondragend",
			onDragEnter: "ondragenter",
			onDragExit: "ondragexit",
			onDragLeave: "ondragleave",
			onDragOver: "ondragover",
			onDragStart: "ondragstart",
			onDrop: "ondrop",
			onDurationChange: "ondurationchange",
			onEmptied: "onemptied",
			onEnd: "onend",
			onEnded: "onended",
			onError: "onerror",
			onFocus: "onfocus",
			onFocusIn: "onfocusin",
			onFocusOut: "onfocusout",
			onHashChange: "onhashchange",
			onInput: "oninput",
			onInvalid: "oninvalid",
			onKeyDown: "onkeydown",
			onKeyPress: "onkeypress",
			onKeyUp: "onkeyup",
			onLoad: "onload",
			onLoadedData: "onloadeddata",
			onLoadedMetadata: "onloadedmetadata",
			onLoadStart: "onloadstart",
			onMessage: "onmessage",
			onMouseDown: "onmousedown",
			onMouseEnter: "onmouseenter",
			onMouseLeave: "onmouseleave",
			onMouseMove: "onmousemove",
			onMouseOut: "onmouseout",
			onMouseOver: "onmouseover",
			onMouseUp: "onmouseup",
			onMouseWheel: "onmousewheel",
			onOffline: "onoffline",
			onOnline: "ononline",
			onPageHide: "onpagehide",
			onPageShow: "onpageshow",
			onPaste: "onpaste",
			onPause: "onpause",
			onPlay: "onplay",
			onPlaying: "onplaying",
			onPopState: "onpopstate",
			onProgress: "onprogress",
			onRateChange: "onratechange",
			onRepeat: "onrepeat",
			onReset: "onreset",
			onResize: "onresize",
			onScroll: "onscroll",
			onSeeked: "onseeked",
			onSeeking: "onseeking",
			onSelect: "onselect",
			onShow: "onshow",
			onStalled: "onstalled",
			onStorage: "onstorage",
			onSubmit: "onsubmit",
			onSuspend: "onsuspend",
			onTimeUpdate: "ontimeupdate",
			onToggle: "ontoggle",
			onUnload: "onunload",
			onVolumeChange: "onvolumechange",
			onWaiting: "onwaiting",
			onZoom: "onzoom",
			overlinePosition: "overline-position",
			overlineThickness: "overline-thickness",
			paintOrder: "paint-order",
			panose1: "panose-1",
			pointerEvents: "pointer-events",
			referrerPolicy: "referrerpolicy",
			renderingIntent: "rendering-intent",
			shapeRendering: "shape-rendering",
			stopColor: "stop-color",
			stopOpacity: "stop-opacity",
			strikethroughPosition: "strikethrough-position",
			strikethroughThickness: "strikethrough-thickness",
			strokeDashArray: "stroke-dasharray",
			strokeDashOffset: "stroke-dashoffset",
			strokeLineCap: "stroke-linecap",
			strokeLineJoin: "stroke-linejoin",
			strokeMiterLimit: "stroke-miterlimit",
			strokeOpacity: "stroke-opacity",
			strokeWidth: "stroke-width",
			tabIndex: "tabindex",
			textAnchor: "text-anchor",
			textDecoration: "text-decoration",
			textRendering: "text-rendering",
			transformOrigin: "transform-origin",
			typeOf: "typeof",
			underlinePosition: "underline-position",
			underlineThickness: "underline-thickness",
			unicodeBidi: "unicode-bidi",
			unicodeRange: "unicode-range",
			unitsPerEm: "units-per-em",
			vAlphabetic: "v-alphabetic",
			vHanging: "v-hanging",
			vIdeographic: "v-ideographic",
			vMathematical: "v-mathematical",
			vectorEffect: "vector-effect",
			vertAdvY: "vert-adv-y",
			vertOriginX: "vert-origin-x",
			vertOriginY: "vert-origin-y",
			wordSpacing: "word-spacing",
			writingMode: "writing-mode",
			xHeight: "x-height",
			playbackOrder: "playbackorder",
			timelineBegin: "timelinebegin"
		},
		properties: {
			about: Ar,
			accentHeight: Sr,
			accumulate: null,
			additive: null,
			alignmentBaseline: null,
			alphabetic: Sr,
			amplitude: Sr,
			arabicForm: null,
			ascent: Sr,
			attributeName: null,
			attributeType: null,
			azimuth: Sr,
			bandwidth: null,
			baselineShift: null,
			baseFrequency: null,
			baseProfile: null,
			bbox: null,
			begin: null,
			bias: Sr,
			by: null,
			calcMode: null,
			capHeight: Sr,
			className: vr,
			clip: null,
			clipPath: null,
			clipPathUnits: null,
			clipRule: null,
			color: null,
			colorInterpolation: null,
			colorInterpolationFilters: null,
			colorProfile: null,
			colorRendering: null,
			content: null,
			contentScriptType: null,
			contentStyleType: null,
			crossOrigin: null,
			cursor: null,
			cx: null,
			cy: null,
			d: null,
			dataType: null,
			defaultAction: null,
			descent: Sr,
			diffuseConstant: Sr,
			direction: null,
			display: null,
			dur: null,
			divisor: Sr,
			dominantBaseline: null,
			download: kr,
			dx: null,
			dy: null,
			edgeMode: null,
			editable: null,
			elevation: Sr,
			enableBackground: null,
			end: null,
			event: null,
			exponent: Sr,
			externalResourcesRequired: null,
			fill: null,
			fillOpacity: Sr,
			fillRule: null,
			filter: null,
			filterRes: null,
			filterUnits: null,
			floodColor: null,
			floodOpacity: null,
			focusable: null,
			focusHighlight: null,
			fontFamily: null,
			fontSize: null,
			fontSizeAdjust: null,
			fontStretch: null,
			fontStyle: null,
			fontVariant: null,
			fontWeight: null,
			format: null,
			fr: null,
			from: null,
			fx: null,
			fy: null,
			g1: xr,
			g2: xr,
			glyphName: xr,
			glyphOrientationHorizontal: null,
			glyphOrientationVertical: null,
			glyphRef: null,
			gradientTransform: null,
			gradientUnits: null,
			handler: null,
			hanging: Sr,
			hatchContentUnits: null,
			hatchUnits: null,
			height: null,
			href: null,
			hrefLang: null,
			horizAdvX: Sr,
			horizOriginX: Sr,
			horizOriginY: Sr,
			id: null,
			ideographic: Sr,
			imageRendering: null,
			initialVisibility: null,
			in: null,
			in2: null,
			intercept: Sr,
			k: Sr,
			k1: Sr,
			k2: Sr,
			k3: Sr,
			k4: Sr,
			kernelMatrix: Ar,
			kernelUnitLength: null,
			keyPoints: null,
			keySplines: null,
			keyTimes: null,
			kerning: null,
			lang: null,
			lengthAdjust: null,
			letterSpacing: null,
			lightingColor: null,
			limitingConeAngle: Sr,
			local: null,
			markerEnd: null,
			markerMid: null,
			markerStart: null,
			markerHeight: null,
			markerUnits: null,
			markerWidth: null,
			mask: null,
			maskContentUnits: null,
			maskUnits: null,
			mathematical: null,
			max: null,
			media: null,
			mediaCharacterEncoding: null,
			mediaContentEncodings: null,
			mediaSize: Sr,
			mediaTime: null,
			method: null,
			min: null,
			mode: null,
			name: null,
			navDown: null,
			navDownLeft: null,
			navDownRight: null,
			navLeft: null,
			navNext: null,
			navPrev: null,
			navRight: null,
			navUp: null,
			navUpLeft: null,
			navUpRight: null,
			numOctaves: null,
			observer: null,
			offset: null,
			onAbort: null,
			onActivate: null,
			onAfterPrint: null,
			onBeforePrint: null,
			onBegin: null,
			onCancel: null,
			onCanPlay: null,
			onCanPlayThrough: null,
			onChange: null,
			onClick: null,
			onClose: null,
			onCopy: null,
			onCueChange: null,
			onCut: null,
			onDblClick: null,
			onDrag: null,
			onDragEnd: null,
			onDragEnter: null,
			onDragExit: null,
			onDragLeave: null,
			onDragOver: null,
			onDragStart: null,
			onDrop: null,
			onDurationChange: null,
			onEmptied: null,
			onEnd: null,
			onEnded: null,
			onError: null,
			onFocus: null,
			onFocusIn: null,
			onFocusOut: null,
			onHashChange: null,
			onInput: null,
			onInvalid: null,
			onKeyDown: null,
			onKeyPress: null,
			onKeyUp: null,
			onLoad: null,
			onLoadedData: null,
			onLoadedMetadata: null,
			onLoadStart: null,
			onMessage: null,
			onMouseDown: null,
			onMouseEnter: null,
			onMouseLeave: null,
			onMouseMove: null,
			onMouseOut: null,
			onMouseOver: null,
			onMouseUp: null,
			onMouseWheel: null,
			onOffline: null,
			onOnline: null,
			onPageHide: null,
			onPageShow: null,
			onPaste: null,
			onPause: null,
			onPlay: null,
			onPlaying: null,
			onPopState: null,
			onProgress: null,
			onRateChange: null,
			onRepeat: null,
			onReset: null,
			onResize: null,
			onScroll: null,
			onSeeked: null,
			onSeeking: null,
			onSelect: null,
			onShow: null,
			onStalled: null,
			onStorage: null,
			onSubmit: null,
			onSuspend: null,
			onTimeUpdate: null,
			onToggle: null,
			onUnload: null,
			onVolumeChange: null,
			onWaiting: null,
			onZoom: null,
			opacity: null,
			operator: null,
			order: null,
			orient: null,
			orientation: null,
			origin: null,
			overflow: null,
			overlay: null,
			overlinePosition: Sr,
			overlineThickness: Sr,
			paintOrder: null,
			panose1: null,
			path: null,
			pathLength: Sr,
			patternContentUnits: null,
			patternTransform: null,
			patternUnits: null,
			phase: null,
			ping: vr,
			pitch: null,
			playbackOrder: null,
			pointerEvents: null,
			points: null,
			pointsAtX: Sr,
			pointsAtY: Sr,
			pointsAtZ: Sr,
			preserveAlpha: null,
			preserveAspectRatio: null,
			primitiveUnits: null,
			propagate: null,
			property: Ar,
			r: null,
			radius: null,
			referrerPolicy: null,
			refX: null,
			refY: null,
			rel: Ar,
			rev: Ar,
			renderingIntent: null,
			repeatCount: null,
			repeatDur: null,
			requiredExtensions: Ar,
			requiredFeatures: Ar,
			requiredFonts: Ar,
			requiredFormats: Ar,
			resource: null,
			restart: null,
			result: null,
			rotate: null,
			rx: null,
			ry: null,
			scale: null,
			seed: null,
			shapeRendering: null,
			side: null,
			slope: null,
			snapshotTime: null,
			specularConstant: Sr,
			specularExponent: Sr,
			spreadMethod: null,
			spacing: null,
			startOffset: null,
			stdDeviation: null,
			stemh: null,
			stemv: null,
			stitchTiles: null,
			stopColor: null,
			stopOpacity: null,
			strikethroughPosition: Sr,
			strikethroughThickness: Sr,
			string: null,
			stroke: null,
			strokeDashArray: Ar,
			strokeDashOffset: null,
			strokeLineCap: null,
			strokeLineJoin: null,
			strokeMiterLimit: Sr,
			strokeOpacity: Sr,
			strokeWidth: null,
			style: null,
			surfaceScale: Sr,
			syncBehavior: null,
			syncBehaviorDefault: null,
			syncMaster: null,
			syncTolerance: null,
			syncToleranceDefault: null,
			systemLanguage: Ar,
			tabIndex: Sr,
			tableValues: null,
			target: null,
			targetX: Sr,
			targetY: Sr,
			textAnchor: null,
			textDecoration: null,
			textRendering: null,
			textLength: null,
			timelineBegin: null,
			title: null,
			transformBehavior: null,
			type: null,
			typeOf: Ar,
			to: null,
			transform: null,
			transformOrigin: null,
			u1: null,
			u2: null,
			underlinePosition: Sr,
			underlineThickness: Sr,
			unicode: null,
			unicodeBidi: null,
			unicodeRange: null,
			unitsPerEm: Sr,
			values: null,
			vAlphabetic: Sr,
			vMathematical: Sr,
			vectorEffect: null,
			vHanging: Sr,
			vIdeographic: Sr,
			version: null,
			vertAdvY: Sr,
			vertOriginX: Sr,
			vertOriginY: Sr,
			viewBox: null,
			viewTarget: null,
			visibility: null,
			width: null,
			widths: null,
			wordSpacing: null,
			writingMode: null,
			x: null,
			x1: null,
			x2: null,
			xChannelSelector: null,
			xHeight: Sr,
			y: null,
			y1: null,
			y2: null,
			yChannelSelector: null,
			z: null,
			zoomAndPan: null
		},
		space: "svg",
		transform: Rr
	}), Gr = Lr({
		properties: {
			xLinkActuate: null,
			xLinkArcRole: null,
			xLinkHref: null,
			xLinkRole: null,
			xLinkShow: null,
			xLinkTitle: null,
			xLinkType: null
		},
		space: "xlink",
		transform: (e, t) => "xlink:" + t.slice(5).toLowerCase()
	}), Br = Lr({
		attributes: { xmlnsxlink: "xmlns:xlink" },
		properties: {
			xmlnsXLink: null,
			xmlns: null
		},
		space: "xmlns",
		transform: Mr
	}), Dr = Lr({
		properties: {
			xmlBase: null,
			xmlLang: null,
			xmlSpace: null
		},
		space: "xml",
		transform: (e, t) => "xml:" + t.slice(3).toLowerCase()
	}), Fr = /[A-Z]/g, Ur = /-[a-z]/g, jr = /^data[-\w.:]+$/i;
	function Wr(e) {
		return "-" + e.toLowerCase();
	}
	function zr(e) {
		return e.charAt(1).toUpperCase();
	}
	const qr = fr([
		$r,
		Tr,
		Gr,
		Br,
		Dr
	], "html"), Hr = fr([
		$r,
		Or,
		Gr,
		Br,
		Dr
	], "svg"), Vr = {}.hasOwnProperty;
	const Xr = /["&'<>`]/g, Kr = /[\uD800-\uDBFF][\uDC00-\uDFFF]/g, Zr = /[\x01-\t\v\f\x0E-\x1F\x7F\x81\x8D\x8F\x90\x9D\xA0-\uFFFF]/g, Qr = /[|\\{}()[\]^$+*?.]/g, Yr = /* @__PURE__ */ new WeakMap();
	function Jr(e, t) {
		return e = e.replace(t.subset ? function(e) {
			let t = Yr.get(e);
			t || (t = function(e) {
				const t = [];
				let n = -1;
				for (; ++n < e.length;) t.push(e[n].replace(Qr, "\\$&"));
				return new RegExp("(?:" + t.join("|") + ")", "g");
			}(e), Yr.set(e, t));
			return t;
		}(t.subset) : Xr, n), t.subset || t.escapeOnly ? e : e.replace(Kr, function(e, n, r) {
			return t.format(1024 * (e.charCodeAt(0) - 55296) + e.charCodeAt(1) - 56320 + 65536, r.charCodeAt(n + 2), t);
		}).replace(Zr, n);
		function n(e, n, r) {
			return t.format(e.charCodeAt(0), r.charCodeAt(n + 1), t);
		}
	}
	const eo = /[\dA-Fa-f]/;
	const to = /\d/;
	const no = [
		"AElig",
		"AMP",
		"Aacute",
		"Acirc",
		"Agrave",
		"Aring",
		"Atilde",
		"Auml",
		"COPY",
		"Ccedil",
		"ETH",
		"Eacute",
		"Ecirc",
		"Egrave",
		"Euml",
		"GT",
		"Iacute",
		"Icirc",
		"Igrave",
		"Iuml",
		"LT",
		"Ntilde",
		"Oacute",
		"Ocirc",
		"Ograve",
		"Oslash",
		"Otilde",
		"Ouml",
		"QUOT",
		"REG",
		"THORN",
		"Uacute",
		"Ucirc",
		"Ugrave",
		"Uuml",
		"Yacute",
		"aacute",
		"acirc",
		"acute",
		"aelig",
		"agrave",
		"amp",
		"aring",
		"atilde",
		"auml",
		"brvbar",
		"ccedil",
		"cedil",
		"cent",
		"copy",
		"curren",
		"deg",
		"divide",
		"eacute",
		"ecirc",
		"egrave",
		"eth",
		"euml",
		"frac12",
		"frac14",
		"frac34",
		"gt",
		"iacute",
		"icirc",
		"iexcl",
		"igrave",
		"iquest",
		"iuml",
		"laquo",
		"lt",
		"macr",
		"micro",
		"middot",
		"nbsp",
		"not",
		"ntilde",
		"oacute",
		"ocirc",
		"ograve",
		"ordf",
		"ordm",
		"oslash",
		"otilde",
		"ouml",
		"para",
		"plusmn",
		"pound",
		"quot",
		"raquo",
		"reg",
		"sect",
		"shy",
		"sup1",
		"sup2",
		"sup3",
		"szlig",
		"thorn",
		"times",
		"uacute",
		"ucirc",
		"ugrave",
		"uml",
		"uuml",
		"yacute",
		"yen",
		"yuml"
	], ro = {
		nbsp: "\xA0",
		iexcl: "¡",
		cent: "¢",
		pound: "£",
		curren: "¤",
		yen: "¥",
		brvbar: "¦",
		sect: "§",
		uml: "¨",
		copy: "©",
		ordf: "ª",
		laquo: "«",
		not: "¬",
		shy: "­",
		reg: "®",
		macr: "¯",
		deg: "°",
		plusmn: "±",
		sup2: "²",
		sup3: "³",
		acute: "´",
		micro: "µ",
		para: "¶",
		middot: "·",
		cedil: "¸",
		sup1: "¹",
		ordm: "º",
		raquo: "»",
		frac14: "¼",
		frac12: "½",
		frac34: "¾",
		iquest: "¿",
		Agrave: "À",
		Aacute: "Á",
		Acirc: "Â",
		Atilde: "Ã",
		Auml: "Ä",
		Aring: "Å",
		AElig: "Æ",
		Ccedil: "Ç",
		Egrave: "È",
		Eacute: "É",
		Ecirc: "Ê",
		Euml: "Ë",
		Igrave: "Ì",
		Iacute: "Í",
		Icirc: "Î",
		Iuml: "Ï",
		ETH: "Ð",
		Ntilde: "Ñ",
		Ograve: "Ò",
		Oacute: "Ó",
		Ocirc: "Ô",
		Otilde: "Õ",
		Ouml: "Ö",
		times: "×",
		Oslash: "Ø",
		Ugrave: "Ù",
		Uacute: "Ú",
		Ucirc: "Û",
		Uuml: "Ü",
		Yacute: "Ý",
		THORN: "Þ",
		szlig: "ß",
		agrave: "à",
		aacute: "á",
		acirc: "â",
		atilde: "ã",
		auml: "ä",
		aring: "å",
		aelig: "æ",
		ccedil: "ç",
		egrave: "è",
		eacute: "é",
		ecirc: "ê",
		euml: "ë",
		igrave: "ì",
		iacute: "í",
		icirc: "î",
		iuml: "ï",
		eth: "ð",
		ntilde: "ñ",
		ograve: "ò",
		oacute: "ó",
		ocirc: "ô",
		otilde: "õ",
		ouml: "ö",
		divide: "÷",
		oslash: "ø",
		ugrave: "ù",
		uacute: "ú",
		ucirc: "û",
		uuml: "ü",
		yacute: "ý",
		thorn: "þ",
		yuml: "ÿ",
		fnof: "ƒ",
		Alpha: "Α",
		Beta: "Β",
		Gamma: "Γ",
		Delta: "Δ",
		Epsilon: "Ε",
		Zeta: "Ζ",
		Eta: "Η",
		Theta: "Θ",
		Iota: "Ι",
		Kappa: "Κ",
		Lambda: "Λ",
		Mu: "Μ",
		Nu: "Ν",
		Xi: "Ξ",
		Omicron: "Ο",
		Pi: "Π",
		Rho: "Ρ",
		Sigma: "Σ",
		Tau: "Τ",
		Upsilon: "Υ",
		Phi: "Φ",
		Chi: "Χ",
		Psi: "Ψ",
		Omega: "Ω",
		alpha: "α",
		beta: "β",
		gamma: "γ",
		delta: "δ",
		epsilon: "ε",
		zeta: "ζ",
		eta: "η",
		theta: "θ",
		iota: "ι",
		kappa: "κ",
		lambda: "λ",
		mu: "μ",
		nu: "ν",
		xi: "ξ",
		omicron: "ο",
		pi: "π",
		rho: "ρ",
		sigmaf: "ς",
		sigma: "σ",
		tau: "τ",
		upsilon: "υ",
		phi: "φ",
		chi: "χ",
		psi: "ψ",
		omega: "ω",
		thetasym: "ϑ",
		upsih: "ϒ",
		piv: "ϖ",
		bull: "•",
		hellip: "…",
		prime: "′",
		Prime: "″",
		oline: "‾",
		frasl: "⁄",
		weierp: "℘",
		image: "ℑ",
		real: "ℜ",
		trade: "™",
		alefsym: "ℵ",
		larr: "←",
		uarr: "↑",
		rarr: "→",
		darr: "↓",
		harr: "↔",
		crarr: "↵",
		lArr: "⇐",
		uArr: "⇑",
		rArr: "⇒",
		dArr: "⇓",
		hArr: "⇔",
		forall: "∀",
		part: "∂",
		exist: "∃",
		empty: "∅",
		nabla: "∇",
		isin: "∈",
		notin: "∉",
		ni: "∋",
		prod: "∏",
		sum: "∑",
		minus: "−",
		lowast: "∗",
		radic: "√",
		prop: "∝",
		infin: "∞",
		ang: "∠",
		and: "∧",
		or: "∨",
		cap: "∩",
		cup: "∪",
		int: "∫",
		there4: "∴",
		sim: "∼",
		cong: "≅",
		asymp: "≈",
		ne: "≠",
		equiv: "≡",
		le: "≤",
		ge: "≥",
		sub: "⊂",
		sup: "⊃",
		nsub: "⊄",
		sube: "⊆",
		supe: "⊇",
		oplus: "⊕",
		otimes: "⊗",
		perp: "⊥",
		sdot: "⋅",
		lceil: "⌈",
		rceil: "⌉",
		lfloor: "⌊",
		rfloor: "⌋",
		lang: "〈",
		rang: "〉",
		loz: "◊",
		spades: "♠",
		clubs: "♣",
		hearts: "♥",
		diams: "♦",
		quot: "\"",
		amp: "&",
		lt: "<",
		gt: ">",
		OElig: "Œ",
		oelig: "œ",
		Scaron: "Š",
		scaron: "š",
		Yuml: "Ÿ",
		circ: "ˆ",
		tilde: "˜",
		ensp: " ",
		emsp: " ",
		thinsp: " ",
		zwnj: "‌",
		zwj: "‍",
		lrm: "‎",
		rlm: "‏",
		ndash: "–",
		mdash: "—",
		lsquo: "‘",
		rsquo: "’",
		sbquo: "‚",
		ldquo: "“",
		rdquo: "”",
		bdquo: "„",
		dagger: "†",
		Dagger: "‡",
		permil: "‰",
		lsaquo: "‹",
		rsaquo: "›",
		euro: "€"
	}, oo = [
		"cent",
		"copy",
		"divide",
		"gt",
		"lt",
		"not",
		"para",
		"times"
	], so = {}.hasOwnProperty, ao = {};
	let io;
	for (io in ro) so.call(ro, io) && (ao[ro[io]] = io);
	const lo = /[^\dA-Za-z]/;
	function co(e, t, n) {
		let r, o = function(e, t, n) {
			const r = "&#x" + e.toString(16).toUpperCase();
			return n && t && !eo.test(String.fromCharCode(t)) ? r : r + ";";
		}(e, t, n.omitOptionalSemicolons);
		if ((n.useNamedReferences || n.useShortestReferences) && (r = function(e, t, n, r) {
			const o = String.fromCharCode(e);
			if (so.call(ao, o)) {
				const e = ao[o], s = "&" + e;
				return n && no.includes(e) && !oo.includes(e) && (!r || t && 61 !== t && lo.test(String.fromCharCode(t))) ? s : s + ";";
			}
			return "";
		}(e, t, n.omitOptionalSemicolons, n.attribute)), (n.useShortestReferences || !r) && n.useShortestReferences) {
			const r = function(e, t, n) {
				const r = "&#" + String(e);
				return n && t && !to.test(String.fromCharCode(t)) ? r : r + ";";
			}(e, t, n.omitOptionalSemicolons);
			r.length < o.length && (o = r);
		}
		return r && (!n.useShortestReferences || r.length < o.length) ? r : o;
	}
	function uo(e, t) {
		return Jr(e, Object.assign({ format: co }, t));
	}
	const ho = /^>|^->|<!--|-->|--!>|<!-$/g, po = [">"], go = ["<", ">"];
	function fo(e, t) {
		const n = String(e);
		if ("string" != typeof t) throw new TypeError("Expected character");
		let r = 0, o = n.indexOf(t);
		for (; -1 !== o;) r++, o = n.indexOf(t, o + t.length);
		return r;
	}
	function mo(e, t) {
		const n = t || {};
		return ("" === e[e.length - 1] ? [...e, ""] : e).join((n.padRight ? " " : "") + "," + (!1 === n.padLeft ? "" : " ")).trim();
	}
	function yo(e) {
		return e.join(" ").trim();
	}
	const bo = /[ \t\n\f\r]/g;
	function wo(e) {
		return "object" == typeof e ? "text" === e.type && ko(e.value) : ko(e);
	}
	function ko(e) {
		return "" === e.replace(bo, "");
	}
	const _o = vo(1), Co = vo(-1), So = [];
	function vo(e) {
		return function(t, n, r) {
			const o = t ? t.children : So;
			let s = (n || 0) + e, a = o[s];
			if (!r) for (; a && wo(a);) s += e, a = o[s];
			return a;
		};
	}
	const xo = {}.hasOwnProperty;
	function Ao(e) {
		return function(t, n, r) {
			return xo.call(e, t.tagName) && e[t.tagName](t, n, r);
		};
	}
	const Eo = Ao({
		body: function(e, t, n) {
			const r = _o(n, t);
			return !r || "comment" !== r.type;
		},
		caption: No,
		colgroup: No,
		dd: function(e, t, n) {
			const r = _o(n, t);
			return !r || "element" === r.type && ("dt" === r.tagName || "dd" === r.tagName);
		},
		dt: function(e, t, n) {
			const r = _o(n, t);
			return Boolean(r && "element" === r.type && ("dt" === r.tagName || "dd" === r.tagName));
		},
		head: No,
		html: function(e, t, n) {
			const r = _o(n, t);
			return !r || "comment" !== r.type;
		},
		li: function(e, t, n) {
			const r = _o(n, t);
			return !r || "element" === r.type && "li" === r.tagName;
		},
		optgroup: function(e, t, n) {
			const r = _o(n, t);
			return !r || "element" === r.type && "optgroup" === r.tagName;
		},
		option: function(e, t, n) {
			const r = _o(n, t);
			return !r || "element" === r.type && ("option" === r.tagName || "optgroup" === r.tagName);
		},
		p: function(e, t, n) {
			const r = _o(n, t);
			return r ? "element" === r.type && ("address" === r.tagName || "article" === r.tagName || "aside" === r.tagName || "blockquote" === r.tagName || "details" === r.tagName || "div" === r.tagName || "dl" === r.tagName || "fieldset" === r.tagName || "figcaption" === r.tagName || "figure" === r.tagName || "footer" === r.tagName || "form" === r.tagName || "h1" === r.tagName || "h2" === r.tagName || "h3" === r.tagName || "h4" === r.tagName || "h5" === r.tagName || "h6" === r.tagName || "header" === r.tagName || "hgroup" === r.tagName || "hr" === r.tagName || "main" === r.tagName || "menu" === r.tagName || "nav" === r.tagName || "ol" === r.tagName || "p" === r.tagName || "pre" === r.tagName || "section" === r.tagName || "table" === r.tagName || "ul" === r.tagName) : !n || !("element" === n.type && ("a" === n.tagName || "audio" === n.tagName || "del" === n.tagName || "ins" === n.tagName || "map" === n.tagName || "noscript" === n.tagName || "video" === n.tagName));
		},
		rp: Io,
		rt: Io,
		tbody: function(e, t, n) {
			const r = _o(n, t);
			return !r || "element" === r.type && ("tbody" === r.tagName || "tfoot" === r.tagName);
		},
		td: Po,
		tfoot: function(e, t, n) {
			return !_o(n, t);
		},
		th: Po,
		thead: function(e, t, n) {
			const r = _o(n, t);
			return Boolean(r && "element" === r.type && ("tbody" === r.tagName || "tfoot" === r.tagName));
		},
		tr: function(e, t, n) {
			const r = _o(n, t);
			return !r || "element" === r.type && "tr" === r.tagName;
		}
	});
	function No(e, t, n) {
		const r = _o(n, t, !0);
		return !r || "comment" !== r.type && !("text" === r.type && wo(r.value.charAt(0)));
	}
	function Io(e, t, n) {
		const r = _o(n, t);
		return !r || "element" === r.type && ("rp" === r.tagName || "rt" === r.tagName);
	}
	function Po(e, t, n) {
		const r = _o(n, t);
		return !r || "element" === r.type && ("td" === r.tagName || "th" === r.tagName);
	}
	const Lo = Ao({
		body: function(e) {
			const t = _o(e, -1, !0);
			return !(t && ("comment" === t.type || "text" === t.type && wo(t.value.charAt(0)) || "element" === t.type && ("meta" === t.tagName || "link" === t.tagName || "script" === t.tagName || "style" === t.tagName || "template" === t.tagName)));
		},
		colgroup: function(e, t, n) {
			const r = Co(n, t), o = _o(e, -1, !0);
			return !(n && r && "element" === r.type && "colgroup" === r.tagName && Eo(r, n.children.indexOf(r), n)) && Boolean(o && "element" === o.type && "col" === o.tagName);
		},
		head: function(e) {
			const t = /* @__PURE__ */ new Set();
			for (const r of e.children) if ("element" === r.type && ("base" === r.tagName || "title" === r.tagName)) {
				if (t.has(r.tagName)) return !1;
				t.add(r.tagName);
			}
			const n = e.children[0];
			return !n || "element" === n.type;
		},
		html: function(e) {
			const t = _o(e, -1);
			return !t || "comment" !== t.type;
		},
		tbody: function(e, t, n) {
			const r = Co(n, t), o = _o(e, -1);
			return (!n || !r || "element" !== r.type || "thead" !== r.tagName && "tbody" !== r.tagName || !Eo(r, n.children.indexOf(r), n)) && Boolean(o && "element" === o.type && "tr" === o.tagName);
		}
	});
	const $o = {
		name: [["	\n\f\r &/=>".split(""), "	\n\f\r \"&'/=>`".split("")], ["\0	\n\f\r \"&'/<=>".split(""), "\0	\n\f\r \"&'/<=>`".split("")]],
		unquoted: [["	\n\f\r &>".split(""), "\0	\n\f\r \"&'<=>`".split("")], ["\0	\n\f\r \"&'<=>`".split(""), "\0	\n\f\r \"&'<=>`".split("")]],
		single: [["&'".split(""), "\"&'`".split("")], ["\0&'".split(""), "\0\"&'`".split("")]],
		double: [["\"&".split(""), "\"&'`".split("")], ["\0\"&".split(""), "\0\"&'`".split("")]]
	};
	function Ro(e, t, n) {
		const r = function(e, t) {
			const n = mr(t);
			let r = t, o = yr;
			if (n in e.normal) return e.property[e.normal[n]];
			if (n.length > 4 && "data" === n.slice(0, 4) && jr.test(t)) {
				if ("-" === t.charAt(4)) {
					const e = t.slice(5).replace(Ur, zr);
					r = "data" + e.charAt(0).toUpperCase() + e.slice(1);
				} else {
					const e = t.slice(4);
					if (!Ur.test(e)) {
						let n = e.replace(Fr, Wr);
						"-" !== n.charAt(0) && (n = "-" + n), t = "data" + n;
					}
				}
				o = Ir;
			}
			return new o(r, t);
		}(e.schema, t), o = e.settings.allowParseErrors && "html" === e.schema.space ? 0 : 1, s = e.settings.allowDangerousCharacters ? 0 : 1;
		let a, i = e.quote;
		if (!r.overloadedBoolean || n !== r.attribute && "" !== n ? !r.boolean && !r.overloadedBoolean || "string" == typeof n && n !== r.attribute && "" !== n || (n = Boolean(n)) : n = !0, null == n || !1 === n || "number" == typeof n && Number.isNaN(n)) return "";
		const l = uo(r.attribute, Object.assign({}, e.settings.characterReferences, { subset: $o.name[o][s] }));
		return !0 === n ? l : (n = Array.isArray(n) ? (r.commaSeparated ? mo : yo)(n, { padLeft: !e.settings.tightCommaSeparatedLists }) : String(n), e.settings.collapseEmptyAttributes && !n ? l : (e.settings.preferUnquoted && (a = uo(n, Object.assign({}, e.settings.characterReferences, {
			attribute: !0,
			subset: $o.unquoted[o][s]
		}))), a !== n && (e.settings.quoteSmart && fo(n, i) > fo(n, e.alternative) && (i = e.alternative), a = i + uo(n, Object.assign({}, e.settings.characterReferences, {
			subset: ("'" === i ? $o.single : $o.double)[o][s],
			attribute: !0
		})) + i), l + (a ? "=" + a : a)));
	}
	const Mo = ["<", "&"];
	function To(e, t, n, r) {
		return !n || "element" !== n.type || "script" !== n.tagName && "style" !== n.tagName ? uo(e.value, Object.assign({}, r.settings.characterReferences, { subset: Mo })) : e.value;
	}
	const Oo = function(e, t) {
		const n = t || {};
		function r(t, ...n) {
			let o = r.invalid;
			const s = r.handlers;
			if (t && Vr.call(t, e)) {
				const n = String(t[e]);
				o = Vr.call(s, n) ? s[n] : r.unknown;
			}
			if (o) return o.call(this, t, ...n);
		}
		return r.handlers = n.handlers || {}, r.invalid = n.invalid, r.unknown = n.unknown, r;
	}("type", {
		invalid: function(e) {
			throw new Error("Expected node, not `" + e + "`");
		},
		unknown: function(e) {
			throw new Error("Cannot compile unknown node `" + e.type + "`");
		},
		handlers: {
			comment: function(e, t, n, r) {
				return r.settings.bogusComments ? "<?" + uo(e.value, Object.assign({}, r.settings.characterReferences, { subset: po })) + ">" : "<!--" + e.value.replace(ho, function(e) {
					return uo(e, Object.assign({}, r.settings.characterReferences, { subset: go }));
				}) + "-->";
			},
			doctype: function(e, t, n, r) {
				return "<!" + (r.settings.upperDoctype ? "DOCTYPE" : "doctype") + (r.settings.tightDoctype ? "" : " ") + "html>";
			},
			element: function(e, t, n, r) {
				const o = r.schema, s = "svg" !== o.space && r.settings.omitOptionalTags;
				let a = "svg" === o.space ? r.settings.closeEmptyElements : r.settings.voids.includes(e.tagName.toLowerCase());
				const i = [];
				let l;
				"html" === o.space && "svg" === e.tagName && (r.schema = Hr);
				const c = function(e, t) {
					const n = [];
					let r, o = -1;
					if (t) {
						for (r in t) if (null !== t[r] && void 0 !== t[r]) {
							const o = Ro(e, r, t[r]);
							o && n.push(o);
						}
					}
					for (; ++o < n.length;) {
						const t = e.settings.tightAttributes ? n[o].charAt(n[o].length - 1) : void 0;
						o !== n.length - 1 && "\"" !== t && "'" !== t && (n[o] += " ");
					}
					return n.join("");
				}(r, e.properties), u = r.all("html" === o.space && "template" === e.tagName ? e.content : e);
				return r.schema = o, u && (a = !1), !c && s && Lo(e, t, n) || (i.push("<", e.tagName, c ? " " + c : ""), a && ("svg" === o.space || r.settings.closeSelfClosing) && (l = c.charAt(c.length - 1), (!r.settings.tightSelfClosing || "/" === l || l && "\"" !== l && "'" !== l) && i.push(" "), i.push("/")), i.push(">")), i.push(u), a || s && Eo(e, t, n) || i.push("</" + e.tagName + ">"), i.join("");
			},
			raw: function(e, t, n, r) {
				return r.settings.allowDangerousHtml ? e.value : To(e, 0, n, r);
			},
			root: function(e, t, n, r) {
				return r.all(e);
			},
			text: To
		}
	});
	const Go = {}, Bo = {}, Do = [];
	function Fo(e, t, n) {
		return Oo(e, t, n, this);
	}
	function Uo(e) {
		const t = [], n = e && e.children || Do;
		let r = -1;
		for (; ++r < n.length;) t[r] = this.one(n[r], r, e);
		return t.join("");
	}
	function jo(e, t) {
		const n = "string" == typeof e ? {} : { ...e.colorReplacements }, r = "string" == typeof e ? e : e.name;
		for (const [o, s] of Object.entries(t?.colorReplacements || {})) "string" == typeof s ? n[o] = s : o === r && Object.assign(n, s);
		return n;
	}
	function Wo(e, t) {
		return e && t?.[e?.toLowerCase()] || e;
	}
	async function zo(e) {
		return Promise.resolve("function" == typeof e ? e() : e).then((e) => e.default || e);
	}
	function qo(e) {
		return !e || [
			"plaintext",
			"txt",
			"text",
			"plain"
		].includes(e);
	}
	function Ho(e) {
		return "none" === e;
	}
	function Vo(e, t) {
		if (!t) return e;
		e.properties ||= {}, e.properties.class ||= [], "string" == typeof e.properties.class && (e.properties.class = e.properties.class.split(/\s+/g)), Array.isArray(e.properties.class) || (e.properties.class = []);
		const n = Array.isArray(t) ? t : t.split(/\s+/g);
		for (const r of n) r && !e.properties.class.includes(r) && e.properties.class.push(r);
		return e;
	}
	function Xo(e, t = !1) {
		if (0 === e.length) return [["", 0]];
		const n = e.split(/(\r?\n)/g);
		let r = 0;
		const o = [];
		for (let s = 0; s < n.length; s += 2) {
			const e = t ? n[s] + (n[s + 1] || "") : n[s];
			o.push([e, r]), r += n[s].length, r += n[s + 1]?.length || 0;
		}
		return o;
	}
	const Ko = "light-dark()", Zo = ["color", "background-color"];
	function Qo(e, t, n, r, o = "css-vars") {
		const s = {
			content: e.content,
			explanation: e.explanation,
			offset: e.offset
		}, a = t.map((t) => Yo(e.variants[t])), i = new Set(a.flatMap((e) => Object.keys(e))), l = {}, c = (e, r) => {
			const o = "color" === r ? "" : "background-color" === r ? "-bg" : `-${r}`;
			return n + t[e] + ("color" === r ? "" : o);
		};
		return a.forEach((e, n) => {
			for (const s of i) {
				const i = e[s] || "inherit";
				if (0 === n && r && Zo.includes(s)) if (r === Ko && a.length > 1) {
					const e = t.findIndex((e) => "light" === e), r = t.findIndex((e) => "dark" === e);
					if (-1 === e || -1 === r) throw new Vt("When using `defaultColor: \"light-dark()\"`, you must provide both `light` and `dark` themes");
					const u = a[e][s] || "inherit", h = a[r][s] || "inherit";
					l[s] = `light-dark(${u}, ${h})`, "css-vars" === o && (l[c(n, s)] = i);
				} else l[s] = i;
				else "css-vars" === o && (l[c(n, s)] = i);
			}
		}), s.htmlStyle = l, s;
	}
	function Yo(e) {
		const t = {};
		if (e.color && (t.color = e.color), e.bgColor && (t["background-color"] = e.bgColor), e.fontStyle) {
			e.fontStyle & un.Italic && (t["font-style"] = "italic"), e.fontStyle & un.Bold && (t["font-weight"] = "bold");
			const n = [];
			e.fontStyle & un.Underline && n.push("underline"), e.fontStyle & un.Strikethrough && n.push("line-through"), n.length && (t["text-decoration"] = n.join(" "));
		}
		return t;
	}
	function Jo(e) {
		return "string" == typeof e ? e : Object.entries(e).map(([e, t]) => `${e}:${t}`).join(";");
	}
	const es = /* @__PURE__ */ new WeakMap();
	function ts(e, t) {
		es.set(e, t);
	}
	function ns(e) {
		return es.get(e);
	}
	var rs = class e {
		_stacks = {};
		lang;
		get themes() {
			return Object.keys(this._stacks);
		}
		get theme() {
			return this.themes[0];
		}
		get _stack() {
			return this._stacks[this.theme];
		}
		static initial(t, n) {
			return new e(Object.fromEntries(function(e) {
				return Array.isArray(e) ? e : [e];
			}(n).map((e) => [e, pr])), t);
		}
		constructor(...e) {
			if (2 === e.length) {
				const [t, n] = e;
				this.lang = n, this._stacks = t;
			} else {
				const [t, n, r] = e;
				this.lang = n, this._stacks = { [r]: t };
			}
		}
		getInternalStack(e = this.theme) {
			return this._stacks[e];
		}
		getScopes(e = this.theme) {
			return function(e) {
				const t = [], n = /* @__PURE__ */ new Set();
				function r(e) {
					if (n.has(e)) return;
					n.add(e);
					const o = e?.nameScopesList?.scopeName;
					o && t.push(o), e.parent && r(e.parent);
				}
				return r(e), t;
			}(this._stacks[e]);
		}
		toJSON() {
			return {
				lang: this.lang,
				theme: this.theme,
				themes: this.themes,
				scopes: this.getScopes()
			};
		}
	};
	function os() {
		const e = /* @__PURE__ */ new WeakMap();
		function t(t) {
			if (!e.has(t.meta)) {
				let n = function(e) {
					if ("number" == typeof e) {
						if (e < 0 || e > t.source.length) throw new Vt(`Invalid decoration offset: ${e}. Code length: ${t.source.length}`);
						return {
							...r.indexToPos(e),
							offset: e
						};
					}
					{
						const t = r.lines[e.line];
						if (void 0 === t) throw new Vt(`Invalid decoration position ${JSON.stringify(e)}. Lines length: ${r.lines.length}`);
						let n = e.character;
						if (n < 0 && (n = t.length + n), n < 0 || n > t.length) throw new Vt(`Invalid decoration position ${JSON.stringify(e)}. Line ${e.line} length: ${t.length}`);
						return {
							...e,
							character: n,
							offset: r.posToIndex(e.line, n)
						};
					}
				};
				const r = function(e) {
					const t = Xo(e, !0).map(([e]) => e);
					return {
						lines: t,
						indexToPos: function(n) {
							if (n === e.length) return {
								line: t.length - 1,
								character: t[t.length - 1].length
							};
							let r = n, o = 0;
							for (const e of t) {
								if (r < e.length) break;
								r -= e.length, o++;
							}
							return {
								line: o,
								character: r
							};
						},
						posToIndex: function(e, n) {
							let r = 0;
							for (let o = 0; o < e; o++) r += t[o].length;
							return r += n, r;
						}
					};
				}(t.source), o = (t.options.decorations || []).map((e) => ({
					...e,
					start: n(e.start),
					end: n(e.end)
				}));
				(function(e) {
					for (let t = 0; t < e.length; t++) {
						const n = e[t];
						if (n.start.offset > n.end.offset) throw new Vt(`Invalid decoration range: ${JSON.stringify(n.start)} - ${JSON.stringify(n.end)}`);
						for (let r = t + 1; r < e.length; r++) {
							const t = e[r], o = n.start.offset <= t.start.offset && t.start.offset < n.end.offset, s = n.start.offset < t.end.offset && t.end.offset <= n.end.offset, a = t.start.offset <= n.start.offset && n.start.offset < t.end.offset, i = t.start.offset < n.end.offset && n.end.offset <= t.end.offset;
							if (o || s || a || i) {
								if (o && s) continue;
								if (a && i) continue;
								if (a && n.start.offset === n.end.offset) continue;
								if (s && t.start.offset === t.end.offset) continue;
								throw new Vt(`Decorations ${JSON.stringify(n.start)} and ${JSON.stringify(t.start)} intersect.`);
							}
						}
					}
				})(o), e.set(t.meta, {
					decorations: o,
					converter: r,
					source: t.source
				});
			}
			return e.get(t.meta);
		}
		return {
			name: "shiki:decorations",
			tokens(e) {
				if (this.options.decorations?.length) return function(e, t) {
					const n = Array.from(t instanceof Set ? t : new Set(t)).sort((e, t) => e - t);
					return n.length ? e.map((e) => e.flatMap((e) => {
						const t = n.filter((t) => e.offset < t && t < e.offset + e.content.length).map((t) => t - e.offset).sort((e, t) => e - t);
						return t.length ? function(e, t) {
							let n = 0;
							const r = [];
							for (const o of t) o > n && r.push({
								...e,
								content: e.content.slice(n, o),
								offset: e.offset + n
							}), n = o;
							return n < e.content.length && r.push({
								...e,
								content: e.content.slice(n),
								offset: e.offset + n
							}), r;
						}(e, t) : e;
					})) : e;
				}(e, t(this).decorations.flatMap((e) => [e.start.offset, e.end.offset]));
			},
			code(e) {
				if (!this.options.decorations?.length) return;
				const n = t(this), r = Array.from(e.children).filter((e) => "element" === e.type && "span" === e.tagName);
				if (r.length !== n.converter.lines.length) throw new Vt(`Number of lines in code element (${r.length}) does not match the number of lines in the source (${n.converter.lines.length}). Failed to apply decorations.`);
				function o(e, t, n, o) {
					const s = r[e];
					let i = "", l = -1, c = -1;
					if (0 === t && (l = 0), 0 === n && (c = 0), n === Number.POSITIVE_INFINITY && (c = s.children.length), -1 === l || -1 === c) for (let r = 0; r < s.children.length; r++) i += ss(s.children[r]), -1 === l && i.length === t && (l = r + 1), -1 === c && i.length === n && (c = r + 1);
					if (-1 === l) throw new Vt(`Failed to find start index for decoration ${JSON.stringify(o.start)}`);
					if (-1 === c) throw new Vt(`Failed to find end index for decoration ${JSON.stringify(o.end)}`);
					const u = s.children.slice(l, c);
					if (o.alwaysWrap || u.length !== s.children.length) if (o.alwaysWrap || 1 !== u.length || "element" !== u[0].type) {
						const e = {
							type: "element",
							tagName: "span",
							properties: {},
							children: u
						};
						a(e, o, "wrapper"), s.children.splice(l, u.length, e);
					} else a(u[0], o, "token");
					else a(s, o, "line");
				}
				function s(e, t) {
					r[e] = a(r[e], t, "line");
				}
				function a(e, t, n) {
					const r = t.properties || {}, o = t.transform || ((e) => e);
					return e.tagName = t.tagName || "span", e.properties = {
						...e.properties,
						...r,
						class: e.properties.class
					}, t.properties?.class && Vo(e, t.properties.class), e = o(e, n) || e;
				}
				const i = [], l = n.decorations.sort((e, t) => t.start.offset - e.start.offset || e.end.offset - t.end.offset);
				for (const t of l) {
					const { start: e, end: n } = t;
					if (e.line === n.line) o(e.line, e.character, n.character, t);
					else if (e.line < n.line) {
						o(e.line, e.character, Number.POSITIVE_INFINITY, t);
						for (let r = e.line + 1; r < n.line; r++) i.unshift(() => s(r, t));
						o(n.line, 0, n.character, t);
					}
				}
				i.forEach((e) => e());
			}
		};
	}
	function ss(e) {
		return "text" === e.type ? e.value : "element" === e.type ? e.children.map(ss).join("") : "";
	}
	const as = [os()];
	function is(e) {
		const t = function(e) {
			const t = [], n = [], r = [];
			for (const o of e) switch (o.enforce) {
				case "pre":
					t.push(o);
					break;
				case "post":
					n.push(o);
					break;
				default: r.push(o);
			}
			return {
				pre: t,
				post: n,
				normal: r
			};
		}(e.transformers || []);
		return [
			...t.pre,
			...t.normal,
			...t.post,
			...as
		];
	}
	var ls = [
		"black",
		"red",
		"green",
		"yellow",
		"blue",
		"magenta",
		"cyan",
		"white",
		"brightBlack",
		"brightRed",
		"brightGreen",
		"brightYellow",
		"brightBlue",
		"brightMagenta",
		"brightCyan",
		"brightWhite"
	], cs = {
		1: "bold",
		2: "dim",
		3: "italic",
		4: "underline",
		7: "reverse",
		8: "hidden",
		9: "strikethrough"
	};
	function us(e, t) {
		const n = e.indexOf("\x1B", t);
		if (-1 !== n && "[" === e[n + 1]) {
			const t = e.indexOf("m", n);
			if (-1 !== t) return {
				sequence: e.substring(n + 2, t).split(";"),
				startPosition: n,
				position: t + 1
			};
		}
		return { position: e.length };
	}
	function hs(e) {
		const t = e.shift();
		if ("2" === t) {
			const t = e.splice(0, 3).map((e) => Number.parseInt(e));
			if (3 !== t.length || t.some((e) => Number.isNaN(e))) return;
			return {
				type: "rgb",
				rgb: t
			};
		}
		if ("5" === t) {
			const t = e.shift();
			if (t) return {
				type: "table",
				index: Number(t)
			};
		}
	}
	function ps(e) {
		const t = [];
		for (; e.length > 0;) {
			const n = e.shift();
			if (!n) continue;
			const r = Number.parseInt(n);
			if (!Number.isNaN(r)) if (0 === r) t.push({ type: "resetAll" });
			else if (r <= 9) cs[r] && t.push({
				type: "setDecoration",
				value: cs[r]
			});
			else if (r <= 29) {
				const e = cs[r - 20];
				e && (t.push({
					type: "resetDecoration",
					value: e
				}), "dim" === e && t.push({
					type: "resetDecoration",
					value: "bold"
				}));
			} else if (r <= 37) t.push({
				type: "setForegroundColor",
				value: {
					type: "named",
					name: ls[r - 30]
				}
			});
			else if (38 === r) {
				const n = hs(e);
				n && t.push({
					type: "setForegroundColor",
					value: n
				});
			} else if (39 === r) t.push({ type: "resetForegroundColor" });
			else if (r <= 47) t.push({
				type: "setBackgroundColor",
				value: {
					type: "named",
					name: ls[r - 40]
				}
			});
			else if (48 === r) {
				const n = hs(e);
				n && t.push({
					type: "setBackgroundColor",
					value: n
				});
			} else 49 === r ? t.push({ type: "resetBackgroundColor" }) : 53 === r ? t.push({
				type: "setDecoration",
				value: "overline"
			}) : 55 === r ? t.push({
				type: "resetDecoration",
				value: "overline"
			}) : r >= 90 && r <= 97 ? t.push({
				type: "setForegroundColor",
				value: {
					type: "named",
					name: ls[r - 90 + 8]
				}
			}) : r >= 100 && r <= 107 && t.push({
				type: "setBackgroundColor",
				value: {
					type: "named",
					name: ls[r - 100 + 8]
				}
			});
		}
		return t;
	}
	var ds = {
		black: "#000000",
		red: "#bb0000",
		green: "#00bb00",
		yellow: "#bbbb00",
		blue: "#0000bb",
		magenta: "#ff00ff",
		cyan: "#00bbbb",
		white: "#eeeeee",
		brightBlack: "#555555",
		brightRed: "#ff5555",
		brightGreen: "#00ff00",
		brightYellow: "#ffff55",
		brightBlue: "#5555ff",
		brightMagenta: "#ff55ff",
		brightCyan: "#55ffff",
		brightWhite: "#ffffff"
	};
	function gs(e = ds) {
		function t(t) {
			return e[t];
		}
		function n(e) {
			return `#${e.map((e) => Math.max(0, Math.min(e, 255)).toString(16).padStart(2, "0")).join("")}`;
		}
		let r;
		function o(e) {
			return function() {
				if (r) return r;
				r = [];
				for (let n = 0; n < ls.length; n++) r.push(t(ls[n]));
				let e = [
					0,
					95,
					135,
					175,
					215,
					255
				];
				for (let t = 0; t < 6; t++) for (let o = 0; o < 6; o++) for (let s = 0; s < 6; s++) r.push(n([
					e[t],
					e[o],
					e[s]
				]));
				let o = 8;
				for (let t = 0; t < 24; t++, o += 10) r.push(n([
					o,
					o,
					o
				]));
				return r;
			}()[e];
		}
		return { value: function(e) {
			switch (e.type) {
				case "named": return t(e.name);
				case "rgb": return n(e.rgb);
				case "table": return o(e.index);
			}
		} };
	}
	const fs = {
		black: "#000000",
		red: "#cd3131",
		green: "#0DBC79",
		yellow: "#E5E510",
		blue: "#2472C8",
		magenta: "#BC3FBC",
		cyan: "#11A8CD",
		white: "#E5E5E5",
		brightBlack: "#666666",
		brightRed: "#F14C4C",
		brightGreen: "#23D18B",
		brightYellow: "#F5F543",
		brightBlue: "#3B8EEA",
		brightMagenta: "#D670D6",
		brightCyan: "#29B8DB",
		brightWhite: "#FFFFFF"
	};
	function ms(e, t, n) {
		const r = jo(e, n), o = Xo(t), s = gs(Object.fromEntries(ls.map((t) => {
			const n = `terminal.ansi${t[0].toUpperCase()}${t.substring(1)}`;
			return [t, e.colors?.[n] || fs[t]];
		}))), a = function() {
			let e = null, t = null, n = /* @__PURE__ */ new Set();
			return { parse(r) {
				const o = [];
				let s = 0;
				do {
					const a = us(r, s), i = a.sequence ? r.substring(s, a.startPosition) : r.substring(s);
					if (i.length > 0 && o.push({
						value: i,
						foreground: e,
						background: t,
						decorations: new Set(n)
					}), a.sequence) {
						const r = ps(a.sequence);
						for (const o of r) "resetAll" === o.type ? (e = null, t = null, n.clear()) : "resetForegroundColor" === o.type ? e = null : "resetBackgroundColor" === o.type ? t = null : "resetDecoration" === o.type && n.delete(o.value);
						for (const o of r) "setForegroundColor" === o.type ? e = o.value : "setBackgroundColor" === o.type ? t = o.value : "setDecoration" === o.type && n.add(o.value);
					}
					s = a.position;
				} while (s < r.length);
				return o;
			} };
		}();
		return o.map((t) => a.parse(t[0]).map((n) => {
			let o, a;
			n.decorations.has("reverse") ? (o = n.background ? s.value(n.background) : e.bg, a = n.foreground ? s.value(n.foreground) : e.fg) : (o = n.foreground ? s.value(n.foreground) : e.fg, a = n.background ? s.value(n.background) : void 0), o = Wo(o, r), a = Wo(a, r), n.decorations.has("dim") && (o = function(e) {
				const t = e.match(/#([0-9a-f]{3,8})/i);
				if (t) {
					const e = t[1];
					if (8 === e.length) {
						const t = Math.round(Number.parseInt(e.slice(6, 8), 16) / 2).toString(16).padStart(2, "0");
						return `#${e.slice(0, 6)}${t}`;
					}
					if (6 === e.length) return `#${e}80`;
					if (4 === e.length) {
						const t = e[0], n = e[1], r = e[2], o = e[3];
						return `#${t}${t}${n}${n}${r}${r}${Math.round(Number.parseInt(`${o}${o}`, 16) / 2).toString(16).padStart(2, "0")}`;
					}
					if (3 === e.length) {
						const t = e[0], n = e[1], r = e[2];
						return `#${t}${t}${n}${n}${r}${r}80`;
					}
				}
				const n = e.match(/var\((--[\w-]+-ansi-[\w-]+)\)/);
				return n ? `var(${n[1]}-dim)` : e;
			}(o));
			let i = un.None;
			return n.decorations.has("bold") && (i |= un.Bold), n.decorations.has("italic") && (i |= un.Italic), n.decorations.has("underline") && (i |= un.Underline), n.decorations.has("strikethrough") && (i |= un.Strikethrough), {
				content: n.value,
				offset: t[1],
				color: o,
				bgColor: a,
				fontStyle: i
			};
		}));
	}
	function ys(e, t, n = {}) {
		const { theme: r = e.getLoadedThemes()[0] } = n, o = e.resolveLangAlias(n.lang || "text");
		if (qo(o) || Ho(r)) return Xo(t).map((e) => [{
			content: e[0],
			offset: e[1]
		}]);
		const { theme: s, colorMap: a } = e.setTheme(r);
		if ("ansi" === o) return ms(s, t, n);
		const i = e.getLanguage(n.lang || "text");
		if (n.grammarState) {
			if (n.grammarState.lang !== i.name) throw new Vt(`Grammar state language "${n.grammarState.lang}" does not match highlight language "${i.name}"`);
			if (!n.grammarState.themes.includes(s.name)) throw new Vt(`Grammar state themes "${n.grammarState.themes}" do not contain highlight theme "${s.name}"`);
		}
		return function(e, t, n, r, o) {
			const s = bs(e, t, n, r, o), a = new rs(s.stateStack, t.name, n.name);
			return ts(s.tokens, a), s.tokens;
		}(t, i, s, a, n);
	}
	function bs(e, t, n, r, o) {
		const s = jo(n, o), { tokenizeMaxLineLength: a = 0, tokenizeTimeLimit: i = 500 } = o, l = Xo(e);
		let c = o.grammarState ? function(e, t) {
			if (!(e instanceof rs)) throw new Vt("Invalid grammar state");
			return e.getInternalStack(t);
		}(o.grammarState, n.name) ?? pr : null != o.grammarContextCode ? bs(o.grammarContextCode, t, n, r, {
			...o,
			grammarState: void 0,
			grammarContextCode: void 0
		}).stateStack : pr, u = [];
		const h = [];
		for (let p = 0, d = l.length; p < d; p++) {
			const [e, d] = l[p];
			if ("" === e) {
				u = [], h.push([]);
				continue;
			}
			if (a > 0 && e.length >= a) {
				u = [], h.push([{
					content: e,
					offset: d,
					color: "",
					fontStyle: 0
				}]);
				continue;
			}
			let g, f, m;
			o.includeExplanation && (g = t.tokenizeLine(e, c, i), f = g.tokens, m = 0);
			const y = t.tokenizeLine2(e, c, i), b = y.tokens.length / 2;
			for (let t = 0; t < b; t++) {
				const a = y.tokens[2 * t], i = t + 1 < b ? y.tokens[2 * t + 2] : e.length;
				if (a === i) continue;
				const l = y.tokens[2 * t + 1], c = Wo(r[fn.getForeground(l)], s), h = fn.getFontStyle(l), p = {
					content: e.substring(a, i),
					offset: d + a,
					color: c,
					fontStyle: h
				};
				if (o.includeExplanation) {
					const t = [];
					if ("scopeName" !== o.includeExplanation) for (const e of n.settings) {
						let n;
						switch (typeof e.scope) {
							case "string":
								n = e.scope.split(/,/).map((e) => e.trim());
								break;
							case "object":
								n = e.scope;
								break;
							default: continue;
						}
						t.push({
							settings: e,
							selectors: n.map((e) => e.split(/ /))
						});
					}
					p.explanation = [];
					let r = 0;
					for (; a + r < i;) {
						const n = f[m], s = e.substring(n.startIndex, n.endIndex);
						r += s.length, p.explanation.push({
							content: s,
							scopes: "scopeName" === o.includeExplanation ? ws(n.scopes) : ks(t, n.scopes)
						}), m += 1;
					}
				}
				u.push(p);
			}
			h.push(u), u = [], c = y.ruleStack;
		}
		return {
			tokens: h,
			stateStack: c
		};
	}
	function ws(e) {
		return e.map((e) => ({ scopeName: e }));
	}
	function ks(e, t) {
		const n = [];
		for (let r = 0, o = t.length; r < o; r++) {
			const o = t[r];
			n[r] = {
				scopeName: o,
				themeMatches: Ss(e, o, t.slice(0, r))
			};
		}
		return n;
	}
	function _s(e, t) {
		return e === t || t.substring(0, e.length) === e && "." === t[e.length];
	}
	function Cs(e, t, n) {
		if (!_s(e[e.length - 1], t)) return !1;
		let r = e.length - 2, o = n.length - 1;
		for (; r >= 0 && o >= 0;) _s(e[r], n[o]) && (r -= 1), o -= 1;
		return -1 === r;
	}
	function Ss(e, t, n) {
		const r = [];
		for (const { selectors: o, settings: s } of e) for (const e of o) if (Cs(e, t, n)) {
			r.push(s);
			break;
		}
		return r;
	}
	function vs(e, t, n) {
		const r = Object.entries(n.themes).filter((e) => e[1]).map((e) => ({
			color: e[0],
			theme: e[1]
		})), o = r.map((r) => {
			const o = ys(e, t, {
				...n,
				theme: r.theme
			});
			return {
				tokens: o,
				state: ns(o),
				theme: "string" == typeof r.theme ? r.theme : r.theme.name
			};
		}), s = function(...e) {
			const t = e.map(() => []), n = e.length;
			for (let r = 0; r < e[0].length; r++) {
				const o = e.map((e) => e[r]), s = t.map(() => []);
				t.forEach((e, t) => e.push(s[t]));
				const a = o.map(() => 0), i = o.map((e) => e[0]);
				for (; i.every((e) => e);) {
					const e = Math.min(...i.map((e) => e.content.length));
					for (let t = 0; t < n; t++) {
						const n = i[t];
						n.content.length === e ? (s[t].push(n), a[t] += 1, i[t] = o[t][a[t]]) : (s[t].push({
							...n,
							content: n.content.slice(0, e)
						}), i[t] = {
							...n,
							content: n.content.slice(e),
							offset: n.offset + e
						});
					}
				}
			}
			return t;
		}(...o.map((e) => e.tokens)), a = s[0].map((e, t) => e.map((e, o) => {
			const a = {
				content: e.content,
				variants: {},
				offset: e.offset
			};
			return "includeExplanation" in n && n.includeExplanation && (a.explanation = e.explanation), s.forEach((e, n) => {
				const { content: s, explanation: i, offset: l, ...c } = e[t][o];
				a.variants[r[n].color] = c;
			}), a;
		})), i = o[0].state ? new rs(Object.fromEntries(o.map((e) => [e.theme, e.state?.getInternalStack(e.theme)])), o[0].state.lang) : void 0;
		return i && ts(a, i), a;
	}
	function xs(e, t, n) {
		let r, o, s, a, i, l;
		if ("themes" in n) {
			const { defaultColor: c = "light", cssVariablePrefix: u = "--shiki-", colorsRendering: h = "css-vars" } = n, p = Object.entries(n.themes).filter((e) => e[1]).map((e) => ({
				color: e[0],
				theme: e[1]
			})).sort((e, t) => e.color === c ? -1 : t.color === c ? 1 : 0);
			if (0 === p.length) throw new Vt("`themes` option must not be empty");
			const d = vs(e, t, n);
			if (l = ns(d), c && Ko !== c && !p.find((e) => e.color === c)) throw new Vt(`\`themes\` option must contain the defaultColor key \`${c}\``);
			const g = p.map((t) => e.getTheme(t.theme)), f = p.map((e) => e.color);
			s = d.map((e) => e.map((e) => Qo(e, f, u, c, h))), l && ts(s, l);
			const m = p.map((e) => jo(e.theme, n));
			o = As(p, g, m, u, c, "fg", h), r = As(p, g, m, u, c, "bg", h), a = `shiki-themes ${g.map((e) => e.name).join(" ")}`, i = c ? void 0 : [o, r].join(";");
		} else {
			if (!("theme" in n)) throw new Vt("Invalid options, either `theme` or `themes` must be provided");
			{
				const i = jo(n.theme, n);
				s = ys(e, t, n);
				const c = e.getTheme(n.theme);
				r = Wo(c.bg, i), o = Wo(c.fg, i), a = c.name, l = ns(s);
			}
		}
		return {
			tokens: s,
			fg: o,
			bg: r,
			themeName: a,
			rootStyle: i,
			grammarState: l
		};
	}
	function As(e, t, n, r, o, s, a) {
		return e.map((i, l) => {
			const c = Wo(t[l][s], n[l]) || "inherit", u = `${r + i.color}${"bg" === s ? "-bg" : ""}:${c}`;
			if (0 === l && o) {
				if (o === Ko && e.length > 1) {
					const r = e.findIndex((e) => "light" === e.color), o = e.findIndex((e) => "dark" === e.color);
					if (-1 === r || -1 === o) throw new Vt("When using `defaultColor: \"light-dark()\"`, you must provide both `light` and `dark` themes");
					return `light-dark(${Wo(t[r][s], n[r]) || "inherit"}, ${Wo(t[o][s], n[o]) || "inherit"});${u}`;
				}
				return c;
			}
			return "css-vars" === a ? u : null;
		}).filter((e) => !!e).join(";");
	}
	function Es(e, t, n, r = {
		meta: {},
		options: n,
		codeToHast: (t, n) => Es(e, t, n),
		codeToTokens: (t, n) => xs(e, t, n)
	}) {
		let o = t;
		for (const g of is(n)) o = g.preprocess?.call(r, o, n) || o;
		let { tokens: s, fg: a, bg: i, themeName: l, rootStyle: c, grammarState: u } = xs(e, o, n);
		const { mergeWhitespaces: h = !0, mergeSameStyleTokens: p = !1 } = n;
		!0 === h ? s = function(e) {
			return e.map((e) => {
				const t = [];
				let n, r = "";
				return e.forEach((o, s) => {
					const a = !(o.fontStyle && (o.fontStyle & un.Underline || o.fontStyle & un.Strikethrough));
					a && o.content.match(/^\s+$/) && e[s + 1] ? (void 0 === n && (n = o.offset), r += o.content) : r ? (a ? t.push({
						...o,
						offset: n,
						content: r + o.content
					}) : t.push({
						content: r,
						offset: n
					}, o), n = void 0, r = "") : t.push(o);
				}), t;
			});
		}(s) : "never" === h && (s = function(e) {
			return e.map((e) => e.flatMap((e) => {
				if (e.content.match(/^\s+$/)) return e;
				const t = e.content.match(/^(\s*)(.*?)(\s*)$/);
				if (!t) return e;
				const [, n, r, o] = t;
				if (!n && !o) return e;
				const s = [{
					...e,
					offset: e.offset + n.length,
					content: r
				}];
				return n && s.unshift({
					content: n,
					offset: e.offset
				}), o && s.push({
					content: o,
					offset: e.offset + n.length + r.length
				}), s;
			}));
		}(s)), p && (s = function(e) {
			return e.map((e) => {
				const t = [];
				for (const n of e) {
					if (0 === t.length) {
						t.push({ ...n });
						continue;
					}
					const e = t[t.length - 1], r = Jo(e.htmlStyle || Yo(e)), o = Jo(n.htmlStyle || Yo(n)), s = e.fontStyle && (e.fontStyle & un.Underline || e.fontStyle & un.Strikethrough), a = n.fontStyle && (n.fontStyle & un.Underline || n.fontStyle & un.Strikethrough);
					s || a || r !== o ? t.push({ ...n }) : e.content += n.content;
				}
				return t;
			});
		}(s));
		const d = {
			...r,
			get source() {
				return o;
			}
		};
		for (const g of is(n)) s = g.tokens?.call(d, s) || s;
		return function(e, t, n, r = ns(e)) {
			const o = is(t), s = [], a = {
				type: "root",
				children: []
			}, { structure: i = "classic", tabindex: l = "0" } = t, c = { class: `shiki ${t.themeName || ""}` };
			!1 !== t.rootStyle && (null != t.rootStyle ? c.style = t.rootStyle : c.style = `background-color:${t.bg};color:${t.fg}`);
			!1 !== l && null != l && (c.tabindex = l.toString());
			for (const [f, m] of Object.entries(t.meta || {})) f.startsWith("_") || (c[f] = m);
			let u = {
				type: "element",
				tagName: "pre",
				properties: c,
				children: [],
				data: t.data
			}, h = {
				type: "element",
				tagName: "code",
				properties: {},
				children: s
			};
			const p = [], d = {
				...n,
				structure: i,
				addClassToHast: Vo,
				get source() {
					return n.source;
				},
				get tokens() {
					return e;
				},
				get options() {
					return t;
				},
				get root() {
					return a;
				},
				get pre() {
					return u;
				},
				get code() {
					return h;
				},
				get lines() {
					return p;
				}
			};
			if (e.forEach((e, t) => {
				t && ("inline" === i ? a.children.push({
					type: "element",
					tagName: "br",
					properties: {},
					children: []
				}) : "classic" === i && s.push({
					type: "text",
					value: "\n"
				}));
				let n = {
					type: "element",
					tagName: "span",
					properties: { class: "line" },
					children: []
				}, r = 0;
				for (const s of e) {
					let e = {
						type: "element",
						tagName: "span",
						properties: { ...s.htmlAttrs },
						children: [{
							type: "text",
							value: s.content
						}]
					};
					const l = Jo(s.htmlStyle || Yo(s));
					l && (e.properties.style = l);
					for (const a of o) e = a?.span?.call(d, e, t + 1, r, n, s) || e;
					"inline" === i ? a.children.push(e) : "classic" === i && n.children.push(e), r += s.content.length;
				}
				if ("classic" === i) {
					for (const e of o) n = e?.line?.call(d, n, t + 1) || n;
					p.push(n), s.push(n);
				} else "inline" === i && p.push(n);
			}), "classic" === i) {
				for (const e of o) h = e?.code?.call(d, h) || h;
				u.children.push(h);
				for (const e of o) u = e?.pre?.call(d, u) || u;
				a.children.push(u);
			} else if ("inline" === i) {
				const e = [];
				let t = {
					type: "element",
					tagName: "span",
					properties: { class: "line" },
					children: []
				};
				for (const r of a.children) "element" === r.type && "br" === r.tagName ? (e.push(t), t = {
					type: "element",
					tagName: "span",
					properties: { class: "line" },
					children: []
				}) : "element" !== r.type && "text" !== r.type || t.children.push(r);
				e.push(t);
				let n = {
					type: "element",
					tagName: "code",
					properties: {},
					children: e
				};
				for (const r of o) n = r?.code?.call(d, n) || n;
				a.children = [];
				for (let r = 0; r < n.children.length; r++) {
					r > 0 && a.children.push({
						type: "element",
						tagName: "br",
						properties: {},
						children: []
					});
					const e = n.children[r];
					"element" === e.type && a.children.push(...e.children);
				}
			}
			let g = a;
			for (const f of o) g = f?.root?.call(d, g) || g;
			r && ts(g, r);
			return g;
		}(s, {
			...n,
			fg: a,
			bg: i,
			themeName: l,
			rootStyle: !1 !== n.rootStyle && (n.rootStyle ?? c)
		}, d, u);
	}
	const Ns = function(e, t) {
		const n = t || Go, r = n.quote || "\"", o = "\"" === r ? "'" : "\"";
		if ("\"" !== r && "'" !== r) throw new Error("Invalid quote `" + r + "`, expected `'` or `\"`");
		return {
			one: Fo,
			all: Uo,
			settings: {
				omitOptionalTags: n.omitOptionalTags || !1,
				allowParseErrors: n.allowParseErrors || !1,
				allowDangerousCharacters: n.allowDangerousCharacters || !1,
				quoteSmart: n.quoteSmart || !1,
				preferUnquoted: n.preferUnquoted || !1,
				tightAttributes: n.tightAttributes || !1,
				upperDoctype: n.upperDoctype || !1,
				tightDoctype: n.tightDoctype || !1,
				bogusComments: n.bogusComments || !1,
				tightCommaSeparatedLists: n.tightCommaSeparatedLists || !1,
				tightSelfClosing: n.tightSelfClosing || !1,
				collapseEmptyAttributes: n.collapseEmptyAttributes || !1,
				allowDangerousHtml: n.allowDangerousHtml || !1,
				voids: n.voids || dr,
				characterReferences: n.characterReferences || Bo,
				closeSelfClosing: n.closeSelfClosing || !1,
				closeEmptyElements: n.closeEmptyElements || !1
			},
			schema: "svg" === n.space ? Hr : qr,
			quote: r,
			alternative: o
		}.one(Array.isArray(e) ? {
			type: "root",
			children: e
		} : e, void 0, void 0);
	};
	const Is = "#333333", Ps = "#bbbbbb", Ls = "#fffffe", $s = "#1e1e1e", Rs = "__shiki_resolved";
	function Ms(e) {
		if (e?.[Rs]) return e;
		const t = { ...e };
		t.tokenColors && !t.settings && (t.settings = t.tokenColors, delete t.tokenColors), t.type ||= "dark", t.colorReplacements = { ...t.colorReplacements }, t.settings ||= [];
		let { bg: n, fg: r } = t;
		if (!n || !r) {
			const e = t.settings ? t.settings.find((e) => !e.name && !e.scope) : void 0;
			e?.settings?.foreground && (r = e.settings.foreground), e?.settings?.background && (n = e.settings.background), !r && t?.colors?.["editor.foreground"] && (r = t.colors["editor.foreground"]), !n && t?.colors?.["editor.background"] && (n = t.colors["editor.background"]), r || (r = "light" === t.type ? Is : Ps), n || (n = "light" === t.type ? Ls : $s), t.fg = r, t.bg = n;
		}
		t.settings[0] && t.settings[0].settings && !t.settings[0].scope || t.settings.unshift({ settings: {
			foreground: t.fg,
			background: t.bg
		} });
		let o = 0;
		const s = /* @__PURE__ */ new Map();
		function a(e) {
			if (s.has(e)) return s.get(e);
			o += 1;
			const n = `#${o.toString(16).padStart(8, "0").toLowerCase()}`;
			return t.colorReplacements?.[`#${n}`] ? a(e) : (s.set(e, n), n);
		}
		t.settings = t.settings.map((e) => {
			const n = e.settings?.foreground && !e.settings.foreground.startsWith("#"), r = e.settings?.background && !e.settings.background.startsWith("#");
			if (!n && !r) return e;
			const o = {
				...e,
				settings: { ...e.settings }
			};
			if (n) {
				const n = a(e.settings.foreground);
				t.colorReplacements[n] = e.settings.foreground, o.settings.foreground = n;
			}
			if (r) {
				const n = a(e.settings.background);
				t.colorReplacements[n] = e.settings.background, o.settings.background = n;
			}
			return o;
		});
		for (const i of Object.keys(t.colors || {})) if (("editor.foreground" === i || "editor.background" === i || i.startsWith("terminal.ansi")) && !t.colors[i]?.startsWith("#")) {
			const e = a(t.colors[i]);
			t.colorReplacements[e] = t.colors[i], t.colors[i] = e;
		}
		return Object.defineProperty(t, Rs, {
			enumerable: !1,
			writable: !1,
			value: !0
		}), t;
	}
	async function Ts(e) {
		return Array.from(new Set((await Promise.all(e.filter((e) => {
			return !("ansi" === (t = e) || qo(t));
			var t;
		}).map(async (e) => await zo(e).then((e) => Array.isArray(e) ? e : [e])))).flat()));
	}
	async function Os(e) {
		return (await Promise.all(e.map(async (e) => function(e) {
			return Ho(e);
		}(e) ? null : Ms(await zo(e))))).filter((e) => !!e);
	}
	var Gs = class extends Error {
		constructor(e) {
			super(e), this.name = "ShikiError";
		}
	};
	function Bs(e, t) {
		if (!t) return e;
		if (t[e]) {
			const n = /* @__PURE__ */ new Set([e]);
			for (; t[e];) {
				if (e = t[e], n.has(e)) throw new Gs(`Circular alias \`${Array.from(n).join(" -> ")} -> ${e}\``);
				n.add(e);
			}
		}
		return e;
	}
	var Ds = class extends hr {
		constructor(e, t, n, r = {}) {
			super(e), this._resolver = e, this._themes = t, this._langs = n, this._alias = r, this._themes.map((e) => this.loadTheme(e)), this.loadLanguages(this._langs);
		}
		_resolvedThemes = /* @__PURE__ */ new Map();
		_resolvedGrammars = /* @__PURE__ */ new Map();
		_langMap = /* @__PURE__ */ new Map();
		_langGraph = /* @__PURE__ */ new Map();
		_textmateThemeCache = /* @__PURE__ */ new WeakMap();
		_loadedThemesCache = null;
		_loadedLanguagesCache = null;
		getTheme(e) {
			return "string" == typeof e ? this._resolvedThemes.get(e) : this.loadTheme(e);
		}
		loadTheme(e) {
			const t = Ms(e);
			return t.name && (this._resolvedThemes.set(t.name, t), this._loadedThemesCache = null), t;
		}
		getLoadedThemes() {
			return this._loadedThemesCache || (this._loadedThemesCache = [...this._resolvedThemes.keys()]), this._loadedThemesCache;
		}
		setTheme(e) {
			let t = this._textmateThemeCache.get(e);
			t || (t = on.createFromRawTheme(e), this._textmateThemeCache.set(e, t)), this._syncRegistry.setTheme(t);
		}
		getGrammar(e) {
			return e = Bs(e, this._alias), this._resolvedGrammars.get(e);
		}
		loadLanguage(e) {
			if (this.getGrammar(e.name)) return;
			const t = new Set([...this._langMap.values()].filter((t) => t.embeddedLangsLazy?.includes(e.name)));
			this._resolver.addLanguage(e);
			const n = {
				balancedBracketSelectors: e.balancedBracketSelectors || ["*"],
				unbalancedBracketSelectors: e.unbalancedBracketSelectors || []
			};
			this._syncRegistry._rawGrammars.set(e.scopeName, e);
			const r = this.loadGrammarWithConfiguration(e.scopeName, 1, n);
			if (r.name = e.name, this._resolvedGrammars.set(e.name, r), e.aliases && e.aliases.forEach((t) => {
				this._alias[t] = e.name;
			}), this._loadedLanguagesCache = null, t.size) for (const o of t) this._resolvedGrammars.delete(o.name), this._loadedLanguagesCache = null, this._syncRegistry?._injectionGrammars?.delete(o.scopeName), this._syncRegistry?._grammars?.delete(o.scopeName), this.loadLanguage(this._langMap.get(o.name));
		}
		dispose() {
			super.dispose(), this._resolvedThemes.clear(), this._resolvedGrammars.clear(), this._langMap.clear(), this._langGraph.clear(), this._loadedThemesCache = null;
		}
		loadLanguages(e) {
			for (const r of e) this.resolveEmbeddedLanguages(r);
			const t = Array.from(this._langGraph.entries()), n = t.filter(([e, t]) => !t);
			if (n.length) {
				const e = t.filter(([e, t]) => !!t && (t.embeddedLanguages || t.embeddedLangs)?.some((e) => n.map(([e]) => e).includes(e))).filter((e) => !n.includes(e));
				throw new Gs(`Missing languages ${n.map(([e]) => `\`${e}\``).join(", ")}, required by ${e.map(([e]) => `\`${e}\``).join(", ")}`);
			}
			for (const [r, o] of t) this._resolver.addLanguage(o);
			for (const [r, o] of t) this.loadLanguage(o);
		}
		getLoadedLanguages() {
			return this._loadedLanguagesCache || (this._loadedLanguagesCache = [.../* @__PURE__ */ new Set([...this._resolvedGrammars.keys(), ...Object.keys(this._alias)])]), this._loadedLanguagesCache;
		}
		resolveEmbeddedLanguages(e) {
			this._langMap.set(e.name, e), this._langGraph.set(e.name, e);
			const t = e.embeddedLanguages ?? e.embeddedLangs;
			if (t) for (const n of t) this._langGraph.set(n, this._langMap.get(n));
		}
	}, Fs = class {
		_langs = /* @__PURE__ */ new Map();
		_scopeToLang = /* @__PURE__ */ new Map();
		_injections = /* @__PURE__ */ new Map();
		_onigLib;
		constructor(e, t) {
			this._onigLib = {
				createOnigScanner: (t) => e.createScanner(t),
				createOnigString: (t) => e.createString(t)
			}, t.forEach((e) => this.addLanguage(e));
		}
		get onigLib() {
			return this._onigLib;
		}
		getLangRegistration(e) {
			return this._langs.get(e);
		}
		loadGrammar(e) {
			return this._scopeToLang.get(e);
		}
		addLanguage(e) {
			this._langs.set(e.name, e), e.aliases && e.aliases.forEach((t) => {
				this._langs.set(t, e);
			}), this._scopeToLang.set(e.scopeName, e), e.injectTo && e.injectTo.forEach((t) => {
				this._injections.get(t) || this._injections.set(t, []), this._injections.get(t).push(e.scopeName);
			});
		}
		getInjections(e) {
			const t = e.split(".");
			let n = [];
			for (let r = 1; r <= t.length; r++) {
				const e = t.slice(0, r).join(".");
				n = [...n, ...this._injections.get(e) || []];
			}
			return n;
		}
	};
	let Us = 0;
	async function js(e) {
		e.engine || function(e, t = 3) {
			t > 3 || console.trace(`[SHIKI DEPRECATE]: ${e}`);
		}("`engine` option is required. Use `createOnigurumaEngine` or `createJavaScriptRegexEngine` to create an engine.");
		const [t, n, r] = await Promise.all([
			Os(e.themes || []),
			Ts(e.langs || []),
			e.engine
		]);
		return function(e) {
			Us += 1, e.warnings;
			let t = !1;
			if (!e.engine) throw new Gs("`engine` option is required for synchronous mode");
			const n = (e.langs || []).flat(1), r = (e.themes || []).flat(1).map(Ms), s = new Ds(new Fs(e.engine, n), r, n, e.langAlias);
			let a;
			function i(e) {
				if ("none" === e) return {
					bg: "",
					fg: "",
					name: "none",
					settings: [],
					type: "dark"
				};
				u();
				const t = s.getTheme(e);
				if (!t) throw new Gs(`Theme \`${e}\` not found, you may need to load it first`);
				return t;
			}
			function l(...e) {
				u(), s.loadLanguages(e.flat(1));
			}
			function c(...e) {
				u();
				for (const t of e.flat(1)) s.loadTheme(t);
			}
			function u() {
				if (t) throw new Gs("Shiki instance has been disposed");
			}
			function h() {
				t || (t = !0, s.dispose(), Us -= 1);
			}
			return {
				setTheme: function(e) {
					u();
					const t = i(e);
					return a !== e && (s.setTheme(t), a = e), {
						theme: t,
						colorMap: s.getColorMap()
					};
				},
				getTheme: i,
				getLanguage: function(e) {
					u();
					const t = s.getGrammar("string" == typeof e ? e : e.name);
					if (!t) throw new Gs(`Language \`${e}\` not found, you may need to load it first`);
					return t;
				},
				getLoadedThemes: function() {
					return u(), s.getLoadedThemes();
				},
				getLoadedLanguages: function() {
					return u(), s.getLoadedLanguages();
				},
				resolveLangAlias: function(t) {
					return Bs(t, e.langAlias);
				},
				loadLanguage: async function(...e) {
					return l(await Ts(e));
				},
				loadLanguageSync: l,
				loadTheme: async function(...e) {
					return u(), c(await Os(e));
				},
				loadThemeSync: c,
				dispose: h,
				[Symbol.dispose]: h
			};
		}({
			...e,
			themes: t,
			langs: n,
			engine: r
		});
	}
	async function Ws(e) {
		const t = await js(e);
		return {
			getLastGrammarState: (...e) => function(...e) {
				if (2 === e.length) return ns(e[1]);
				const [t, n, r = {}] = e, { lang: o = "text", theme: s = t.getLoadedThemes()[0] } = r;
				if (qo(o) || Ho(s)) throw new Vt("Plain language does not have grammar state");
				if ("ansi" === o) throw new Vt("ANSI language does not have grammar state");
				const { theme: a, colorMap: i } = t.setTheme(s), l = t.getLanguage(o);
				return new rs(bs(n, l, a, i, r).stateStack, l.name, a.name);
			}(t, ...e),
			codeToTokensBase: (e, n) => ys(t, e, n),
			codeToTokensWithThemes: (e, n) => vs(t, e, n),
			codeToTokens: (e, n) => xs(t, e, n),
			codeToHast: (e, n) => Es(t, e, n),
			codeToHtml: (e, n) => function(e, t, n) {
				const r = {
					meta: {},
					options: n,
					codeToHast: (t, n) => Es(e, t, n),
					codeToTokens: (t, n) => xs(e, t, n)
				};
				let o = Ns(Es(e, t, n, r));
				for (const s of is(n)) o = s.postprocess?.call(r, o, n) || o;
				return o;
			}(t, e, n),
			getBundledLanguages: () => ({}),
			getBundledThemes: () => ({}),
			...t,
			getInternalContext: () => t
		};
	}
	const zs = {
		color: "",
		fontStyle: 0
	};
	var qs = class extends Error {
		constructor(...e) {
			super(...e), this.name = "TooManyStylePairs";
		}
	};
	const Hs = 511;
	function Vs(e, t) {
		return null === t ? e : {
			fontStyle: t.fontStyle < 0 ? e.fontStyle : t.fontStyle,
			foregroundId: t.foregroundId || e.foregroundId,
			backgroundId: t.backgroundId || e.backgroundId
		};
	}
	function Xs({ fontStyle: e, foregroundId: t, backgroundId: n }) {
		return 1024 * (1024 * e + t) + n;
	}
	const Ks = /* @__PURE__ */ new WeakMap();
	function Zs(e, t) {
		const n = JSON.stringify([
			t.themes.light,
			t.themes.dark,
			t.cssVariablePrefix,
			t.themesVersion
		]);
		let r = Ks.get(e);
		r || (r = /* @__PURE__ */ new Map(), Ks.set(e, r));
		let o = r.get(n);
		return o || (o = function(e, { themes: t, cssVariablePrefix: n }) {
			const r = (t) => {
				const n = e.getTheme(t), r = on.createFromRawTheme(n), o = r.getColorMap(), s = jo(n);
				return {
					theme: r,
					look: ({ foregroundId: e, fontStyle: t }) => ({
						color: Wo(o[e], s),
						fontStyle: t
					})
				};
			}, o = r(t.light), s = r(t.dark), a = (e, t) => Qo({
				content: "",
				offset: 0,
				variants: {
					light: e,
					dark: t
				}
			}, ["light", "dark"], n, !1).htmlStyle, i = [], l = /* @__PURE__ */ new Map(), c = (e, n) => {
				const r = Xs(e) * 2 ** 24 + Xs(n);
				let c = l.get(r);
				if (!c) {
					const u = i.length;
					if (u >= 130305) throw new qs(`Themes ${t.light} and ${t.dark} have too many pairs of styles for one scan, so the block stays plain; a scan per theme has no such limit`);
					c = {
						light: e,
						dark: n,
						htmlStyle: a(o.look(e), s.look(n)),
						standIn: {
							fontStyle: 0,
							foregroundId: u % Hs + 1,
							backgroundId: Math.floor(u / Hs) + 1
						}
					}, i.push(c), l.set(r, c);
				}
				return c;
			}, u = c(o.theme.getDefaults(), s.theme.getDefaults()), h = /* @__PURE__ */ new WeakMap(), p = (e) => {
				if (null === e) return u;
				let t = h.get(e);
				if (!t) {
					const n = p(e.parent);
					t = c(Vs(n.light, o.theme.match(e)), Vs(n.dark, s.theme.match(e))), h.set(e, t);
				}
				return t;
			};
			return {
				theme: {
					getDefaults: () => u.standIn,
					match: (e) => p(e).standIn
				},
				light: o.theme,
				htmlStyleOf: (e) => i[fn.getForeground(e) - 1 + (fn.getBackground(e) - 1) * Hs].htmlStyle,
				uncolored: a(zs, zs)
			};
		}(e, t), r.set(n, o)), o;
	}
	const Qs = 2e3;
	function Ys(e, { lang: t, theme: n, darkTheme: r }) {
		const o = e.getLanguage(t), { fg: s } = e.getTheme(n), a = {
			tokenizeMaxLineLength: Ht(n),
			tokenizeTimeLimit: Qs
		}, i = r && {
			...a,
			themes: {
				light: n,
				dark: r
			},
			cssVariablePrefix: "--diffs-token-"
		};
		let l = { tokens: [] }, c = "", u = 0;
		const h = (r) => {
			if (i) return function(e, t, n, r, o, s) {
				if ("" === n) return {
					tokens: [],
					state: r,
					cut: !1
				};
				const a = Zs(e, o), { tokenizeMaxLineLength: i = 0 } = o;
				if (i > 0 && n.length >= i) return {
					tokens: [{
						content: n,
						offset: 0,
						htmlStyle: a.uncolored
					}],
					state: r,
					cut: !1
				};
				const l = e.getLanguage(t);
				e.setTheme(o.themes.light);
				const c = l.themeProvider;
				c.setTheme(a.theme);
				try {
					const e = l.tokenizeLine2(n, r ?? pr, s), t = [];
					for (let r = 0; r < e.tokens.length; r += 2) {
						const o = e.tokens[r], s = e.tokens[r + 2] ?? n.length;
						o !== s && t.push({
							content: n.slice(o, s),
							offset: o,
							htmlStyle: a.htmlStyleOf(e.tokens[r + 1])
						});
					}
					return {
						tokens: t,
						state: e.ruleStack,
						cut: e.stoppedEarly
					};
				} finally {
					c.setTheme(a.light);
				}
			}(e, t, r, l.state, i, Qs);
			const { tokens: o, grammarState: s } = e.codeToTokens(r, {
				...a,
				theme: n,
				lang: t,
				grammarState: l.grammarState
			});
			return {
				tokens: o[0],
				grammarState: s
			};
		};
		return { append(n) {
			if (e.getLanguage(t) !== o) return "reopen";
			const r = u, a = (c + n).split("\n"), i = [];
			for (c of a) {
				const e = Date.now(), t = h(c.replace(/\r$/, ""));
				if (Date.now() - e >= Qs) return qt("failed");
				i.push(t.tokens.map(({ content: e, color: t, fontStyle: n, htmlStyle: r }) => ({
					length: e.length,
					color: t === s ? void 0 : t,
					fontStyle: n,
					htmlStyle: r
				}))), i.length < a.length && (l = t, u++);
			}
			return {
				from: r,
				lines: i
			};
		} };
	}
	var Js = function(e) {
		const t = Ws({
			engine: e,
			langs: [],
			themes: [Wt, zt]
		});
		return function(e) {
			const t = /* @__PURE__ */ new Map();
			let n = 0;
			const r = (e) => {
				const n = t.get(e)?.block;
				t.delete(e), n?.close?.();
			}, o = async (n, s) => {
				const { text: a, lang: i, theme: l, darkTheme: c } = n, u = [
					i,
					l,
					c
				].join();
				let h = t.get(s);
				if (h?.key !== u || !a.startsWith(h.text)) {
					r(s);
					const t = await e(n);
					if ("string" == typeof t) return qt(t);
					h = {
						block: t,
						key: u,
						text: ""
					};
				}
				t.set(s, {
					...h,
					text: a
				});
				const p = await h.block.append(a.slice(h.text.length));
				return ("reopen" === p || p.error || s < 0) && r(s), "reopen" === p ? o(n, s) : p;
			};
			return {
				color: (e) => o(e, e.block ?? --n).catch(() => qt("failed")),
				close: r
			};
		}(async (e) => {
			const { lang: n, theme: r, darkTheme: o = r, grammar: s, themes: a = [] } = e, i = await t, l = (e) => i.getLoadedThemes().includes(e), c = () => i.getLoadedLanguages().includes(n);
			return i.loadThemeSync(...a.filter(({ name: e }) => !l(e))), s && !c() && function(e, t) {
				const n = () => new Set(e.getLoadedLanguages().map((t) => e.getLanguage(t))), r = n();
				e.loadLanguageSync(t);
				const o = n();
				for (const s of r) o.has(s) || s.dispose();
			}(i, s), c() && l(r) && l(o) ? Ys(i, e) : "not_loaded";
		});
	}(function(e = {}) {
		const t = Object.assign({
			target: "auto",
			cache: /* @__PURE__ */ new Map()
		}, e);
		return t.regexConstructor ||= (e) => function(e, t) {
			return It(e, {
				global: !0,
				hasIndices: !0,
				lazyCompileLength: 3e3,
				rules: {
					allowOrphanBackrefs: !0,
					asciiWordBoundaries: !0,
					captureGroup: !0,
					recursionLimit: 5,
					singleline: !0
				},
				...t
			});
		}(e, { target: t.target }), {
			createScanner: (e) => new Gt(e, t),
			createString: (e) => function(e) {
				return {
					content: !0 === globalThis.appsOneByteLines ? Tt(e) : e,
					id: ++Lt
				};
			}(e)
		};
	}({ forgiving: !0 }));
	self.addEventListener("message", ({ data: e }) => {
		const { id: t, request: n, close: r } = e;
		t && n ? Js.color(n).then((e) => {
			self.postMessage({
				id: t,
				reply: e
			});
		}) : r && Js.close(r);
	});
})();
