//! The store's search page: every product, with the filters beside it.
//! Steam only serves it as markup, so the few fields used are read from
//! that. Nothing here needs a sign-in.

use crate::{Result, StoreClient, html};
use model::AppId;
use reqwest::Url;

const SEARCH: &str = "https://store.steampowered.com/search/";
/// Results per page.
pub const PAGE: u32 = 50;
/// Parameters of the address that aren't filters.
const NOT_FILTERS: [&str; 12] = [
    "term", "sort_by", "maxprice", "cc", "l", "start", "count", "page", "infinite", "json", "snr",
    "ndl",
];

/// What to search for: the words, the order and the ticked filters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Search {
    pub term: String,
    /// Steam's name for the order ("Price_ASC"); empty is by relevance.
    pub sort: String,
    /// "free" or a whole amount in the store's currency; empty is any price.
    pub max_price: String,
    /// The ticked filters as (parameter, value): ("tags", "492").
    pub picks: Vec<(String, String)>,
}

impl Search {
    pub fn term(term: &str) -> Self {
        Self {
            term: term.trim().to_string(),
            ..Default::default()
        }
    }

    pub fn has(&self, param: &str, value: &str) -> bool {
        self.picks.iter().any(|(p, v)| p == param && v == value)
    }

    /// Tick a filter, or take the tick away. A tag can't be both wanted
    /// ("tags") and left out ("untags").
    pub fn toggle(&mut self, param: &str, value: &str) {
        let on = self.has(param, value);
        let other = match param {
            "tags" => "untags",
            "untags" => "tags",
            _ => param,
        };
        self.picks
            .retain(|(p, v)| v != value || p != param && p != other);
        if !on {
            self.picks.push((param.into(), value.into()));
        }
    }

    /// As in the page's web address: "term=portal&tags=492%2C19".
    pub fn to_query(&self) -> String {
        let Ok(mut url) = Url::parse(SEARCH) else {
            return String::new();
        };
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("term", &self.term);
            if !self.sort.is_empty() {
                q.append_pair("sort_by", &self.sort);
            }
            if !self.max_price.is_empty() {
                q.append_pair("maxprice", &self.max_price);
            }
            let mut params: Vec<&str> = Vec::new();
            for (p, _) in &self.picks {
                if !params.contains(&p.as_str()) {
                    params.push(p);
                }
            }
            for p in params {
                let values: Vec<&str> = self
                    .picks
                    .iter()
                    .filter(|(q, _)| q == p)
                    .map(|(_, v)| v.as_str())
                    .collect();
                q.append_pair(p, &values.join(","));
            }
        }
        url.query().unwrap_or_default().to_string()
    }

    pub fn from_query(query: &str) -> Self {
        let mut out = Self::default();
        let Ok(url) = Url::parse(&format!("{SEARCH}?{query}")) else {
            return out;
        };
        for (k, v) in url.query_pairs() {
            match &*k {
                "term" => out.term = v.into_owned(),
                "sort_by" => out.sort = v.into_owned(),
                "maxprice" => out.max_price = v.into_owned(),
                k if NOT_FILTERS.contains(&k) => {}
                k => {
                    for value in v.split(',').filter(|v| !v.is_empty()) {
                        if !out.has(k, value) {
                            out.picks.push((k.to_string(), value.to_string()));
                        }
                    }
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Product {
    App(AppId),
    Package(u32),
    Bundle(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Positive,
    Mixed,
    Negative,
}

/// One result. Texts are as Steam words them, in the store's language.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub product: Product,
    pub name: String,
    pub picture: String,
    /// Windows, macOS, SteamOS and Linux.
    pub platforms: (bool, bool, bool),
    /// "VR Supported" or "VR Only".
    pub vr: Option<String>,
    pub released: String,
    /// What players think, and the numbers behind it.
    pub reviews: Option<(Verdict, String)>,
    /// Empty if it can't be bought.
    pub price: String,
    pub old_price: Option<String>,
    pub discount: u8,
    /// Content descriptor ids (see [`crate::Details::content_descriptors`]).
    pub descriptors: Vec<u32>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Results {
    pub items: Vec<Found>,
    pub total: u64,
    /// How many results have each tag, the most common first.
    pub tags: Vec<(u32, u64)>,
}

/// A filter that can be ticked.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub param: String,
    pub value: String,
    pub label: String,
    /// The heading above it, if a new part of the group starts here.
    pub heading: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// "price", "tags", "os"…
    pub id: String,
    pub title: String,
    pub choices: Vec<Choice>,
}

/// Everything the page can sort and filter by, in the store's language.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Filters {
    pub groups: Vec<Group>,
    /// (what to ask for, its label), from free to any price.
    pub prices: Vec<(String, String)>,
    /// (Steam's name, its label); the first is by relevance.
    pub sorts: Vec<(String, String)>,
}

impl StoreClient {
    /// [`PAGE`] results from `start` on.
    pub async fn search_page(&self, search: &Search, start: u32) -> Result<Results> {
        let url = format!("{SEARCH}results/?{}", search.to_query());
        let q = [
            ("start", start.to_string()),
            ("count", PAGE.to_string()),
            ("ndl", "1".into()),
            ("cc", self.country.clone()),
            ("l", self.language.clone()),
        ];
        Ok(results_from(
            &self
                .http
                .get(url)
                .query(&q)
                .send()
                .await?
                .error_for_status()?
                .text()
                .await?,
        ))
    }

    pub async fn search_filters(&self) -> Result<Filters> {
        let q = [("term", ""), ("cc", &self.country), ("l", &self.language)];
        Ok(filters_from(
            &self
                .http
                .get(SEARCH)
                .query(&q)
                .send()
                .await?
                .error_for_status()?
                .text()
                .await?,
        ))
    }
}

fn between<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let rest = &s[s.find(start)? + start.len()..];
    Some(&rest[..rest.find(end)?])
}

/// The first number in `s`, whatever separates its thousands.
fn first_number(s: &str) -> u64 {
    let Some(i) = s.find(|c: char| c.is_ascii_digit()) else {
        return 0;
    };
    let mut n = 0u64;
    let mut rest = s[i..].chars().peekable();
    while let Some(c) = rest.next() {
        match c.to_digit(10) {
            Some(d) => n = n.saturating_mul(10).saturating_add(d.into()),
            None if matches!(c, ',' | '.' | '\'' | '’' | ' ' | '\u{a0}' | '\u{202f}')
                && rest.peek().is_some_and(char::is_ascii_digit) => {}
            None => break,
        }
    }
    n
}

/// The JSON value that starts right after `name` in one of the page's scripts.
fn json_after<T: serde::de::DeserializeOwned>(page: &str, name: &str) -> Option<T> {
    let rest = page[page.find(name)? + name.len()..].trim_start();
    serde_json::Deserializer::from_str(rest)
        .into_iter::<T>()
        .next()?
        .ok()
}

fn results_from(page: &str) -> Results {
    let tags: Vec<(u32, serde_json::Value)> =
        json_after(page, "PopulateTagFacetData(").unwrap_or_default();
    let count =
        |v: &serde_json::Value| v.as_u64().or_else(|| v.as_str()?.parse().ok()).unwrap_or(0);
    Results {
        items: page
            .split("<a href=\"")
            .skip(1)
            .filter_map(found_from)
            .collect(),
        // "showing 1 - 50 of 322708", or the line above the results.
        total: match between(page, "search_pagination_left\">", "</div>") {
            Some(s) => s
                .split(|c: char| !c.is_ascii_digit())
                .filter_map(|n| n.parse().ok())
                .max()
                .unwrap_or(0),
            None => between(page, "search_results_count\">", "</div>")
                .map(|s| first_number(&html::text(s)))
                .unwrap_or(0),
        },
        tags: tags.iter().map(|(id, n)| (*id, count(n))).collect(),
    }
}

/// A result from its link on, which `row` starts in.
fn found_from(row: &str) -> Option<Found> {
    let row = &row[..row.find("</a>")?];
    if !row.contains("search_result_row") {
        return None;
    }
    let mut path = row
        .split('"')
        .next()?
        .strip_prefix("https://store.steampowered.com/")?
        .split('/');
    let (kind, id) = (path.next()?, path.next()?.split('?').next()?.parse().ok()?);
    let product = match kind {
        "app" => Product::App(id),
        "sub" => Product::Package(id),
        "bundle" => Product::Bundle(id),
        _ => return None,
    };
    let has = |class: &str| row.contains(&format!("platform_img {class}\""));
    let text = |start: &str, end: &str| {
        between(row, start, end)
            .map(html::text)
            .filter(|s| !s.is_empty())
    };
    // A class may be followed by more before the text: `final_price free">`.
    let after = |class: &str| {
        row.find(class)
            .and_then(|i| between(&row[i..], ">", "<"))
            .map(html::text)
            .filter(|s| !s.is_empty())
    };
    let verdict = between(row, "search_review_summary ", "\"").and_then(|v| match v.trim() {
        "positive" => Some(Verdict::Positive),
        "mixed" => Some(Verdict::Mixed),
        "negative" => Some(Verdict::Negative),
        _ => None,
    });
    // "Very Positive<br>85% of the …<br><br>The review score …"
    let numbers = between(row, "data-tooltip-html=\"", "\"")
        .unwrap_or_default()
        .split("&lt;br&gt;")
        .take(2)
        .map(html::text)
        .collect::<Vec<_>>()
        .join("\n");
    let discount = between(row, "data-discount=\"", "\"")
        .and_then(|d| d.parse().ok())
        .unwrap_or(0);
    Some(Found {
        product,
        name: text("class=\"title\">", "</span>")?,
        picture: between(row, "<img src=\"", "\"")
            .map(html::text)
            .and_then(|u| html::valid_http_url(&u))
            .unwrap_or_default(),
        platforms: (has("win"), has("mac"), has("linux")),
        vr: after("class=\"vr_"),
        released: after("search_released").unwrap_or_default(),
        reviews: verdict.map(|v| (v, numbers)),
        price: after("discount_final_price").unwrap_or_default(),
        old_price: after("discount_original_price").filter(|_| discount > 0),
        discount,
        descriptors: json_after(row, "data-ds-descids=\"").unwrap_or_default(),
    })
}

fn filters_from(page: &str) -> Filters {
    let mut groups = Vec::new();
    for part in page.split("data-collapse-name=\"").skip(1) {
        let (Some(id), Some(i)) = (part.split('"').next(), part.find("block_header")) else {
            continue;
        };
        // Its own heading comes first, then those inside it.
        let title = between(&part[i..], "<div>", "</div>")
            .map(html::text)
            .unwrap_or_default();
        let mut heading = None;
        let mut choices = Vec::new();
        for row in part[i..].split("<div class=\"").skip(1) {
            if row.starts_with("block_header") {
                heading = between(row, "<div>", "</div>")
                    .map(html::text)
                    .filter(|h| !h.is_empty());
            } else if row.starts_with("tab_filter_control_row") {
                let attr = |name: &str| {
                    between(row, &format!("data-{name}=\""), "\"")
                        .map(html::text)
                        .filter(|s| !s.is_empty())
                };
                if let (Some(param), Some(value), Some(label)) =
                    (attr("param"), attr("value"), attr("loc"))
                {
                    let value = if value == "__toggle" {
                        "1".into()
                    } else {
                        value
                    };
                    choices.push(Choice {
                        param,
                        value,
                        label,
                        heading: heading.take(),
                    });
                }
            }
        }
        if !title.is_empty() && !choices.is_empty() {
            groups.push(Group {
                id: id.to_string(),
                title,
                choices,
            });
        }
    }
    let plain = |v: &serde_json::Value| match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    let prices: Vec<serde_json::Value> = json_after(page, "rgPriceStopData =").unwrap_or_default();
    // Each order is an entry of the dropdown: `id="Price_ASC" onclick="…" >Lowest Price</a>`.
    let sorts = page
        .split("id=\"sort_by_droplist\"")
        .nth(1)
        .and_then(|l| l.split("</ul>").next())
        .unwrap_or_default();
    Filters {
        groups,
        prices: prices
            .iter()
            .map(|p| (plain(&p["price"]), html::text(&plain(&p["label"]))))
            .collect(),
        sorts: sorts
            .split("<li")
            .skip(1)
            .filter_map(|li| {
                let i = li.find(" id=\"")? + 5;
                let id = li[i..].split('"').next()?;
                let label = html::text(li[i..].split_once('>')?.1.split("</a>").next()?);
                Some((
                    if id == "_ASC" {
                        String::new()
                    } else {
                        id.to_string()
                    },
                    label,
                ))
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Trimmed from real answers.
    const RESULTS: &str = r##"<script>$J( function() {
        PopulateTagFacetData( [[4182,"2659"],[492,"2386"],[19,840]], [], false );
        PopulateLangFilterData( [], ["german"] ); });</script>
        <div class="search_results_count">304,565 results match your search. 14,261 titles have been excluded.</div>
        <div id="search_resultsRows">
        <a href="https://store.steampowered.com/app/236390/War_Thunder/?snr=1_7_7_230_150_3"
         data-ds-appid="236390" data-ds-itemkey="App_236390" data-ds-tagids="[113,3859]" data-ds-descids="[2,5]" onmouseover="GameHover( this, {&quot;type&quot;:&quot;app&quot;} );" class="search_result_row ds_collapse_flag ">
            <div class="search_capsule"><img src="https://shared.fastly.steamstatic.com/a/capsule_231x87.jpg?t=1&amp;x=2" ></div>
            <span class="title">War Thunder &amp; Co</span>
            <div class="search_platforms"><span class="platform_img win"></span><span class="platform_img linux"></span><span class="platform_img group_separator"></span><span class="vr_supported">VR Supported</span></div>
            <div class="search_released responsive_secondrow">
                    15 Aug, 2013                </div>
            <span class="search_review_summary mixed" data-tooltip-html="Mixed&lt;br&gt;48% of the 6,996 user reviews for this game are positive.&lt;br&gt;&lt;br&gt;The review score is calculated."></span>
            <div class="discount_block no_discount search_discount_block"><div class="discount_prices"><div class="discount_final_price free">Free</div></div></div>
        </a>
        <a href="https://store.steampowered.com/bundle/232/Valve_Complete_Pack/?snr=1" data-ds-bundleid="232" class="search_result_row">
            <div class="search_capsule"><img src="javascript:x"></div>
            <span class="title">Valve Complete Pack</span>
            <div class="search_released responsive_secondrow"></div>
            <div class="discount_block search_discount_block" data-price-final="2799" data-bundlediscount="0" data-discount="60"><div class="discount_pct">-60%</div><div class="discount_original_price">69,99€</div><div class="discount_final_price">27,99€</div></div>
        </a>
        <a href="https://store.steampowered.com/search/?term=portal&page=2" onclick="x">2</a>"##;

    const PAGE_HTML: &str = r##"<ul class="dropdownhidden" id="sort_by_droplist" role="listbox"><li ><a role="option" class="x" id="_ASC" onclick="D( 'sort_by', 0, true );" >Relevance</a></li><li ><a role="option" id="Price_ASC" onclick="D( 'sort_by', 3, true );" >Lowest Price</a></li></ul><a id="Other" >No</a>
        <div class="block search_collapse_block" data-collapse-name="price"><div role="button" class="block_header labs_block_header">
            <div>Narrow by Price</div></div>
            <script>var rgPriceStopData = [{"price":"free","label":"Free"},{"price":5,"label":"Under 5,--\u20ac"},{"price":null,"label":"Any Price"}];</script>
            <div class="tab_filter_control_row " data-param="specials" data-value="__toggle" data-loc="Discounts &amp; Events" data-clientside="0"><span class="tab_filter_control" data-param="specials"></span></div></div>
        <div class="block search_collapse_block" data-collapse-name="accessibilityfeatures"><div role="button" class="block_header"><div>Narrow by accessibility feature</div></div>
            <div class="block_header"><div>Gameplay</div></div>
            <div class="tab_filter_control_row " data-param="accessibility" data-value="78" data-loc="Adjustable Difficulty"></div>
            <div class="tab_filter_control_row " data-param="accessibility" data-value="79" data-loc="Save Anytime"></div>
            <div class="block_header"><div>Visual</div></div>
            <div class="tab_filter_control_row " data-param="accessibility" data-value="64" data-loc="Adjustable Text Size"></div></div>"##;

    #[test]
    fn reads_the_results() {
        let r = results_from(RESULTS);
        assert_eq!(
            (r.total, r.tags.clone(), r.items.len()),
            (304_565, vec![(4182, 2659), (492, 2386), (19, 840)], 2)
        );
        let game = &r.items[0];
        assert_eq!(
            (game.product, game.name.as_str(), game.released.as_str()),
            (Product::App(236390), "War Thunder & Co", "15 Aug, 2013")
        );
        assert_eq!(
            (game.platforms, game.vr.as_deref(), game.descriptors.clone()),
            ((true, false, true), Some("VR Supported"), vec![2, 5])
        );
        assert_eq!(
            game.picture,
            "https://shared.fastly.steamstatic.com/a/capsule_231x87.jpg?t=1&x=2"
        );
        assert_eq!(
            game.reviews,
            Some((
                Verdict::Mixed,
                "Mixed\n48% of the 6,996 user reviews for this game are positive.".into()
            ))
        );
        assert_eq!(
            (game.price.as_str(), &game.old_price, game.discount),
            ("Free", &None, 0)
        );
        let bundle = &r.items[1];
        assert_eq!(
            (
                bundle.product,
                bundle.price.as_str(),
                bundle.old_price.as_deref(),
                bundle.discount
            ),
            (Product::Bundle(232), "27,99€", Some("69,99€"), 60)
        );
        assert_eq!(
            (
                bundle.picture.as_str(),
                bundle.released.as_str(),
                &bundle.reviews
            ),
            ("", "", &None)
        );
        // With titles left out, Steam words that line differently.
        let warned = RESULTS.replace("search_results_count", "x")
            + "<div class=\"search_pagination_left\">\n Ergebnisse 1–50 von 322708 </div>";
        assert_eq!(results_from(&warned).total, 322_708);
        assert_eq!(
            results_from("<div class=\"search_results_count\">0 results match your search.</div>"),
            Results::default()
        );
        assert_eq!(
            results_from("<html>something else</html>"),
            Results::default()
        );
    }

    #[test]
    fn reads_the_filters() {
        let f = filters_from(PAGE_HTML);
        let s = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            f.sorts,
            [s("", "Relevance"), s("Price_ASC", "Lowest Price")]
        );
        assert_eq!(
            f.prices,
            [s("free", "Free"), s("5", "Under 5,--€"), s("", "Any Price")]
        );
        assert_eq!(
            f.groups
                .iter()
                .map(|g| (g.id.as_str(), g.title.as_str(), g.choices.len()))
                .collect::<Vec<_>>(),
            [
                ("price", "Narrow by Price", 1),
                (
                    "accessibilityfeatures",
                    "Narrow by accessibility feature",
                    3
                )
            ]
        );
        assert_eq!(
            f.groups[0].choices[0],
            Choice {
                param: "specials".into(),
                value: "1".into(),
                label: "Discounts & Events".into(),
                heading: None
            }
        );
        assert_eq!(
            f.groups[1]
                .choices
                .iter()
                .map(|c| c.heading.as_deref())
                .collect::<Vec<_>>(),
            [Some("Gameplay"), None, Some("Visual")]
        );
        assert_eq!(
            filters_from("<html>something else</html>"),
            Filters::default()
        );
    }

    #[test]
    fn numbers_in_any_language() {
        for (s, n) in [
            ("4,165 Ergebnisse", 4165),
            ("共有 290.289 个", 290_289),
            ("304 565 résultats. 12 titres", 304_565),
            ("1'234", 1234),
            ("4, 5", 4),
            ("none", 0),
        ] {
            assert_eq!(first_number(s), n, "{s}");
        }
    }

    #[test]
    fn the_address_keeps_a_search() {
        let mut s = Search::term(" half life & more ");
        s.sort = "Price_ASC".into();
        s.max_price = "15".into();
        for (p, v) in [
            ("tags", "492"),
            ("os", "linux"),
            ("tags", "19"),
            ("untags", "597"),
        ] {
            s.toggle(p, v);
        }
        assert_eq!(
            s.to_query(),
            "term=half+life+%26+more&sort_by=Price_ASC&maxprice=15&tags=492%2C19&os=linux&untags=597"
        );
        let back = Search::from_query(&s.to_query());
        assert_eq!(
            (back.to_query(), back.term.as_str()),
            (s.to_query(), "half life & more")
        );
        assert_eq!(
            Search::from_query("term=&cc=de&page=3&tags=492,,492").to_query(),
            "term=&tags=492"
        );
        assert_eq!(Search::default().to_query(), "term=");
    }

    #[test]
    fn a_tag_is_wanted_or_left_out() {
        let mut s = Search::default();
        s.toggle("tags", "19");
        s.toggle("category2", "19");
        s.toggle("untags", "19");
        assert!(!s.has("tags", "19") && s.has("untags", "19") && s.has("category2", "19"));
        s.toggle("untags", "19");
        assert_eq!(s.picks, [("category2".to_string(), "19".to_string())]);
    }

    /// Steam's own answers (needs the internet): `cargo test -p store live -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn live_search() {
        for (country, language) in [
            ("de", "german"),
            ("us", "english"),
            ("ru", "russian"),
            ("cn", "schinese"),
        ] {
            let api = StoreClient::new(country, language);
            let f = api.search_filters().await.unwrap();
            assert!(
                f.groups.len() >= 9 && f.prices.len() > 5 && f.sorts.len() > 4,
                "{language}: {f:?}"
            );
            let all = api.search_page(&Search::default(), 0).await.unwrap();
            assert!(
                all.total > 100_000 && all.items.len() == PAGE as usize && all.tags.len() > 10,
                "{language}: {} {}",
                all.total,
                all.items.len()
            );
            let mut s = Search::term("portal");
            s.toggle("specials", "1");
            let first = api.search_page(&s, 0).await.unwrap();
            assert!(
                first.total > 0
                    && first.total < all.total
                    && first
                        .items
                        .iter()
                        .all(|i| i.discount > 0 && i.old_price.is_some()),
                "{language}"
            );
            println!(
                "{language}: {} products, {:?}, {:?}, {:?}",
                all.total, f.sorts[1], f.prices[1], first.items[0]
            );
        }
        let api = StoreClient::new("us", "english");
        let second = api.search_page(&Search::default(), PAGE).await.unwrap();
        assert_eq!(second.items.len(), PAGE as usize);
        assert_eq!(
            api.search_page(&Search::term("zzzzqqqqxx"), 0)
                .await
                .unwrap(),
            Results::default()
        );
    }
}
