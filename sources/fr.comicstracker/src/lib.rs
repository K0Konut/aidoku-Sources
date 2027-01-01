#![no_std]

extern crate alloc;

use aidoku::{
    helpers::uri::{encode_uri, encode_uri_component},
    imports::net::Request,
    prelude::*,
    Chapter, ContentRating, FilterValue, Listing, ListingProvider, Manga, MangaPageResult, Page,
    PageContent, Result, Source, Viewer,
};
use alloc::{
    collections::BTreeMap,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use serde::{de::DeserializeOwned, Deserialize};

const BASE_URL: &str = "https://comics-tracker.net";
const IMAGE_URL: &str = "https://images.comics-tracker.net";
const USER_AGENT: &str = "Mozilla/5.0 (Aidoku)";
const LETTERS: [&str; 24] = [
    "0-9", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q",
    "r", "s", "t", "u", "v", "w",
];
const LAST_LETTER: &str = "x";

#[derive(Deserialize)]
struct NextData<T> {
    props: NextProps<T>,
}

#[derive(Deserialize)]
struct NextProps<T> {
    #[serde(rename = "pageProps")]
    page_props: T,
}

#[derive(Deserialize)]
struct Series {
    id: String,
    title: String,
    year: Option<i32>,
    first_issue_id: Option<String>,
    #[serde(default)]
    albums_vf: i32,
}

#[derive(Deserialize)]
struct Edition {
    id: String,
    french_title: String,
    image: Option<String>,
    langue: Option<String>,
    link: Option<String>,
    issue_ids: Option<Vec<String>>,
    labels: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct SearchResponse {
    items: Vec<Edition>,
    series: Option<Vec<Series>>,
    #[serde(default)]
    has_more: bool,
}

#[derive(Deserialize)]
struct LetterPage {
    series: Vec<Series>,
}

#[derive(Deserialize)]
struct RecentPage {
    editions: Vec<Edition>,
}

#[derive(Deserialize)]
struct Issue {
    id: String,
    writers: Option<Vec<String>>,
    pencillers: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct SeriesInfo {
    title: String,
    year: Option<i32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SeriesPage {
    serie_info: SeriesInfo,
    serie_issues: Vec<Issue>,
    french_editions: Vec<Edition>,
}

#[derive(Deserialize)]
struct EditionPage {
    edition: Edition,
    sommaire: Option<Vec<Issue>>,
}

struct ComicsTracker;

// Manga keys are site paths: "serie/<id>" for a series, "comics/<id>" for a single album.
impl Source for ComicsTracker {
    fn new() -> Self {
        Self
    }

    fn get_search_manga_list(
        &self,
        query: Option<String>,
        page: i32,
        _filters: Vec<FilterValue>,
    ) -> Result<MangaPageResult> {
        // The site's own search box drops "#" too.
        let query = query.unwrap_or_default().replace('#', " ");
        let query = query.trim();
        if query.is_empty() {
            return series_by_letter(page);
        }

        let response: SearchResponse = get(&format!(
            "{BASE_URL}/api/search?q={}&scope=all&langue=vf&page={}&limit=60",
            encode_uri_component(query),
            page.max(1) - 1
        ))?
        .json_owned()?;

        let mut entries = series_entries(response.series.unwrap_or_default());
        entries.extend(edition_entries(response.items));
        Ok(MangaPageResult {
            entries,
            has_next_page: response.has_more,
        })
    }

    fn get_manga_update(
        &self,
        mut manga: Manga,
        needs_details: bool,
        needs_chapters: bool,
    ) -> Result<Manga> {
        let url = format!("{BASE_URL}/{}", manga.key);
        let (title, description, issues, editions) = if manga.key.starts_with("serie/") {
            let page: SeriesPage = get_page_props(&url)?;
            let editions = reading_order(page.french_editions, &page.serie_issues);
            (
                series_title(&page.serie_info.title, page.serie_info.year),
                None,
                page.serie_issues,
                editions,
            )
        } else {
            let page: EditionPage = get_page_props(&url)?;
            (
                page.edition.french_title.clone(),
                page.edition
                    .labels
                    .as_ref()
                    .filter(|labels| !labels.is_empty())
                    .map(|labels| format!("Contient : {}", labels.join(", "))),
                page.sommaire.unwrap_or_default(),
                vec![page.edition],
            )
        };

        if needs_details {
            manga.title = title;
            manga.description = description;
            manga.cover = manga
                .cover
                .or_else(|| editions.first().and_then(edition_cover));
            manga.authors = names(issues.iter().filter_map(|issue| issue.writers.as_ref()));
            manga.artists = names(issues.iter().filter_map(|issue| issue.pencillers.as_ref()));
            manga.url = Some(url);
            manga.content_rating = ContentRating::Safe;
            manga.viewer = Viewer::LeftToRight;
        }

        if needs_chapters {
            // Aidoku expects the newest chapter first.
            manga.chapters = Some(
                editions
                    .into_iter()
                    .rev()
                    .filter(is_french)
                    .map(edition_chapter)
                    .collect(),
            );
        }

        Ok(manga)
    }

    fn get_page_list(&self, _manga: Manga, chapter: Chapter) -> Result<Vec<Page>> {
        let page: EditionPage = get_page_props(&format!("{BASE_URL}/comics/{}", chapter.key))?;
        let Some(link) = page.edition.link else {
            bail!("Cet album n'est pas lisible en ligne");
        };

        let response = get(&format!(
            "{BASE_URL}/api/r2-proxy/list?prefix64={}",
            base64_url(link.as_bytes())
        ))?
        .send()?;
        if response.status_code() != 200 {
            bail!("Lecture refusée par le site ({})", response.status_code());
        }

        // Images are only served with this signature, valid for about a day.
        let signature = response.get_header("x-pages-query").unwrap_or_default();
        let keys: Vec<String> = response.get_json_owned()?;

        Ok(keys
            .into_iter()
            .filter(|key| is_image(key))
            .map(|key| Page {
                content: PageContent::url(format!("{}?{signature}", image_url(&key))),
                ..Default::default()
            })
            .collect())
    }
}

impl ListingProvider for ComicsTracker {
    fn get_manga_list(&self, listing: Listing, page: i32) -> Result<MangaPageResult> {
        if listing.id != "recent" {
            return series_by_letter(page);
        }

        let recent: RecentPage = get_page_props(&format!("{BASE_URL}/recent"))?;
        Ok(MangaPageResult {
            entries: edition_entries(recent.editions),
            has_next_page: false,
        })
    }
}

fn get(url: &str) -> Result<Request> {
    Ok(Request::get(url)?
        .header("User-Agent", USER_AGENT)
        .header("Referer", BASE_URL))
}

/// Reads the JSON that Next.js embeds in every page.
fn get_page_props<T: DeserializeOwned>(url: &str) -> Result<T> {
    let html = get(url)?.string()?;
    let json = html
        .split_once("id=\"__NEXT_DATA__\"")
        .and_then(|(_, rest)| rest.split_once('>'))
        .and_then(|(_, rest)| rest.split_once("</script>"))
        .map(|(json, _)| json);
    let Some(json) = json else {
        bail!("Page introuvable ou format inattendu : {url}");
    };

    match serde_json::from_str::<NextData<T>>(json) {
        Ok(data) => Ok(data.props.page_props),
        Err(error) => bail!("Format inattendu : {error}"),
    }
}

/// The site lists series one letter at a time, so each result page is a letter.
fn series_by_letter(page: i32) -> Result<MangaPageResult> {
    let index = (page.max(1) - 1) as usize;
    let letter = LETTERS.get(index).copied().unwrap_or(LAST_LETTER);
    let data: LetterPage = get_page_props(&format!("{BASE_URL}/series/{letter}"))?;

    Ok(MangaPageResult {
        entries: series_entries(data.series),
        has_next_page: index < LETTERS.len(),
    })
}

fn series_entries(series: Vec<Series>) -> Vec<Manga> {
    series
        .into_iter()
        .filter(|series| series.albums_vf > 0)
        .map(|series| Manga {
            key: format!("serie/{}", series.id),
            title: series_title(&series.title, series.year),
            cover: series
                .first_issue_id
                .map(|id| format!("{BASE_URL}/api/image-proxy/issues/{}?w=400", encode_uri(id))),
            viewer: Viewer::LeftToRight,
            ..Default::default()
        })
        .collect()
}

fn edition_entries(editions: Vec<Edition>) -> Vec<Manga> {
    editions
        .into_iter()
        .filter(is_french)
        .map(|edition| Manga {
            key: format!("comics/{}", edition.id),
            cover: edition_cover(&edition),
            title: edition.french_title,
            viewer: Viewer::LeftToRight,
            ..Default::default()
        })
        .collect()
}

fn edition_chapter(edition: Edition) -> Chapter {
    Chapter {
        url: Some(format!("{BASE_URL}/comics/{}", edition.id)),
        thumbnail: edition_cover(&edition),
        key: edition.id,
        title: Some(edition.french_title),
        language: Some("fr".to_string()),
        ..Default::default()
    }
}

/// Sorts albums by the earliest issue of the series they contain.
fn reading_order(mut editions: Vec<Edition>, issues: &[Issue]) -> Vec<Edition> {
    let positions: BTreeMap<&str, usize> = issues
        .iter()
        .enumerate()
        .map(|(index, issue)| (issue.id.as_str(), index))
        .collect();
    editions.sort_by_cached_key(|edition| {
        edition
            .issue_ids
            .iter()
            .flatten()
            .filter_map(|id| positions.get(id.as_str()).copied())
            .min()
            .unwrap_or(usize::MAX)
    });
    editions
}

fn series_title(title: &str, year: Option<i32>) -> String {
    match year {
        Some(year) => format!("{title} ({year})"),
        None => title.to_string(),
    }
}

fn is_french(edition: &Edition) -> bool {
    edition.langue.as_deref() != Some("vo")
}

fn edition_cover(edition: &Edition) -> Option<String> {
    edition.image.as_deref().map(image_url)
}

fn image_url(key: &str) -> String {
    let path = key
        .split('/')
        .map(encode_uri_component)
        .collect::<Vec<_>>()
        .join("/");
    format!("{IMAGE_URL}/{path}")
}

fn is_image(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    [".jpg", ".jpeg", ".png", ".webp", ".gif"]
        .iter()
        .any(|extension| key.ends_with(extension))
}

/// Turns creator slugs ("jeff_smith") into unique display names.
fn names<'a>(slugs: impl Iterator<Item = &'a Vec<String>>) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for slug in slugs.flatten() {
        let name = slug
            .split('_')
            .filter_map(|word| {
                let mut chars = word.chars();
                let first = chars.next()?;
                Some(first.to_uppercase().chain(chars).collect::<String>())
            })
            .collect::<Vec<_>>()
            .join(" ");
        if !names.contains(&name) {
            names.push(name);
        }
    }
    (!names.is_empty()).then_some(names)
}

/// URL-safe base64 without padding, as the page list endpoint expects.
fn base64_url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut output = String::new();
    for chunk in bytes.chunks(3) {
        let group = chunk
            .iter()
            .chain([0; 2].iter())
            .take(3)
            .fold(0usize, |group, byte| group << 8 | *byte as usize);
        for index in 0..=chunk.len() {
            output.push(ALPHABET[group >> (18 - 6 * index) & 63] as char);
        }
    }
    output
}

register_source!(ComicsTracker, ListingProvider);

// Live tests: they need network access and `aidoku-test-runner`.
#[cfg(test)]
mod test {
    use super::*;
    use aidoku_test::aidoku_test;

    fn update(key: &str) -> Manga {
        let manga = Manga {
            key: key.to_string(),
            ..Default::default()
        };
        ComicsTracker.get_manga_update(manga, true, true).unwrap()
    }

    fn first_page_status(chapter: Chapter) -> i32 {
        let pages = ComicsTracker
            .get_page_list(Manga::default(), chapter)
            .unwrap();
        assert!(pages.len() > 10);
        let PageContent::Url(url, _) = &pages[0].content else {
            panic!("expected an image url");
        };
        get(url).unwrap().send().unwrap().status_code()
    }

    #[aidoku_test]
    fn base64_matches_rfc4648() {
        assert_eq!(base64_url(b"f"), "Zg");
        assert_eq!(base64_url(b"fo"), "Zm8");
        assert_eq!(base64_url(b"foo"), "Zm9v");
        assert_eq!(base64_url(&[0xfb, 0xff]), "-_8");
    }

    #[aidoku_test]
    fn series_albums_are_newest_first_and_readable() {
        let manga = update("serie/bone_1991");
        assert_eq!(manga.title, "Bone (1991)");
        assert_eq!(manga.authors.unwrap()[0], "Jeff Smith");
        let mut chapters = manga.chapters.unwrap();
        assert!(chapters[0].key.ends_with("_t11"));
        assert_eq!(chapters.last().unwrap().key, "bone_1995_t1");
        assert_eq!(first_page_status(chapters.pop().unwrap()), 200);
    }

    #[aidoku_test]
    fn accented_paths_are_readable_and_vo_is_hidden() {
        let chapters = update("serie/uncanny_x-men_1963").chapters.unwrap();
        assert!(chapters.iter().all(|chapter| !chapter.key.contains("_vo")));
        let chapter = chapters
            .into_iter()
            .find(|chapter| chapter.key == "x-men_integrale_1997_ii")
            .unwrap();
        assert_eq!(first_page_status(chapter), 200);
    }

    #[aidoku_test]
    fn search_returns_series_then_albums() {
        let search = |query: &str, page| {
            ComicsTracker
                .get_search_manga_list(Some(query.to_string()), page, Vec::new())
                .unwrap()
        };
        let result = search("bone", 1);
        assert!(result.entries.iter().any(|m| m.key == "serie/bone_1991"));
        assert!(result
            .entries
            .iter()
            .any(|m| m.key == "comics/bone_1995_t1"));
        let first = search("batman", 1);
        let second = search("batman", 2);
        assert!(first.has_next_page);
        assert!(second.entries[0].key != first.entries[0].key);
    }

    #[aidoku_test]
    fn listings_cover_every_letter_and_recent_albums() {
        assert!(series_by_letter(1).unwrap().has_next_page);
        let last = series_by_letter(25).unwrap();
        assert!(!last.entries.is_empty() && !last.has_next_page);

        let listing = Listing {
            id: "recent".to_string(),
            ..Default::default()
        };
        let recent = ComicsTracker.get_manga_list(listing, 1).unwrap().entries;
        let album = update(&recent[0].key);
        assert_eq!(album.chapters.unwrap().len(), 1);
    }
}
