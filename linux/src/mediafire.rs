use crate::{request_once, request_with_retry, safe_filename};
use gtk::glib::{GString, Regex, RegexCompileFlags, RegexMatchFlags};
use reqwest::header::HeaderMap;
use serde::Deserialize;
use std::collections::{HashSet, VecDeque};
use std::error::Error;
use std::io::Read;
use std::sync::atomic::AtomicBool;
use url::Url;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub enum Share<'a> {
    File,
    Folder(&'a str),
}

pub fn share(url: &Url) -> Option<Share<'_>> {
    if !matches!(url.host_str(), Some("mediafire.com" | "www.mediafire.com")) {
        return None;
    }
    let mut path = url.path_segments()?;
    let (kind, key) = (path.next()?, path.next()?);
    if !valid_key(key) {
        return None;
    }
    match kind {
        "file" | "view" => Some(Share::File),
        "folder" => Some(Share::Folder(
            url.fragment().filter(|key| valid_key(key)).unwrap_or(key),
        )),
        _ => None,
    }
}

fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

pub fn resolve_file(
    source: &Url,
    cancelled: &AtomicBool,
    proxy: Option<&Url>,
) -> Result<(Url, Option<String>)> {
    let mut secure_url = source.clone();
    secure_url
        .set_scheme("https")
        .map_err(|_| "Invalid MediaFire share URL")?;
    secure_url.set_fragment(None);
    let html = document(&secure_url, cancelled, proxy, false)?;
    let url = download_button(&html)?
        .ok_or("MediaFire did not expose a public download. Open the share link in your browser to check access.")?;
    let name = url
        .path_segments()
        .and_then(|mut parts| parts.next_back())
        .and_then(|part| {
            percent_encoding::percent_decode_str(&part.replace('+', " "))
                .decode_utf8()
                .ok()
                .map(|name| name.into_owned())
        })
        .filter(|name| safe_filename(name));
    Ok((url, name))
}

fn document(url: &Url, cancelled: &AtomicBool, proxy: Option<&Url>, retry: bool) -> Result<String> {
    let response = if retry {
        request_with_retry(url, &HeaderMap::new(), cancelled, proxy, None)?
    } else {
        request_once(url, &HeaderMap::new(), cancelled, proxy, None)?
    };
    // File landing pages and folder results are metadata, not download payloads.
    const MAX_METADATA: u64 = 8 * 1024 * 1024;
    let mut text = String::new();
    response.take(MAX_METADATA + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_METADATA {
        return Err("MediaFire returned too much metadata".into());
    }
    Ok(text)
}

fn download_button(html: &str) -> Result<Option<Url>> {
    let flags = RegexMatchFlags::DEFAULT;
    let anchors = Regex::new(
        r#"(?i)<a\s+(?:[^>"']|"[^"]*"|'[^']*')*>"#,
        RegexCompileFlags::DEFAULT,
        flags,
    )?
    .unwrap();
    let attributes = Regex::new(
        r#"(?i)\s+([\w:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#,
        RegexCompileFlags::DEFAULT,
        flags,
    )?
    .unwrap();
    let html = GString::from(html.replace('\0', ""));
    if let Some(tags) = anchors.match_(html.as_gstr(), flags) {
        while tags.matches() {
            let tag = tags.fetch(0).unwrap();
            if let Some(values) = attributes.match_(tag.as_gstr(), flags) {
                let mut id = None;
                let mut href = None;
                while values.matches() {
                    let key = values.fetch(1).unwrap();
                    let value = (2..=4)
                        .filter_map(|index| values.fetch(index))
                        .find(|value| !value.is_empty());
                    match key.to_ascii_lowercase().as_str() {
                        "id" => id = value,
                        "href" => href = value,
                        _ => {}
                    }
                    if !values.next()? {
                        break;
                    }
                }
                if id
                    .as_deref()
                    .is_some_and(|id| id.eq_ignore_ascii_case("downloadButton"))
                {
                    if let Some(url) =
                        href.and_then(|href| Url::parse(&href.replace("&amp;", "&")).ok())
                    {
                        if url.scheme() == "https"
                            && url.port_or_known_default() == Some(443)
                            && url.username().is_empty()
                            && url.password().is_none()
                            && url
                                .host_str()
                                .is_some_and(|host| host.ends_with(".mediafire.com"))
                        {
                            return Ok(Some(url));
                        }
                    }
                }
            }
            if !tags.next()? {
                break;
            }
        }
    }
    Ok(None)
}

#[derive(Deserialize)]
struct FolderResult {
    response: FolderResponse,
}

#[derive(Deserialize)]
struct FolderResponse {
    result: String,
    folder_content: Option<FolderContent>,
}

#[derive(Deserialize)]
struct FolderContent {
    #[serde(default)]
    files: Vec<SharedFile>,
    #[serde(default)]
    folders: Vec<Subfolder>,
    more_chunks: String,
}

#[derive(Deserialize)]
struct SharedFile {
    quickkey: String,
    filename: String,
}

#[derive(Deserialize)]
struct Subfolder {
    folderkey: String,
}

pub fn list_folder(
    root: &str,
    cancelled: &AtomicBool,
    proxy: Option<&Url>,
) -> Result<Vec<(String, Url)>> {
    enumerate(root, |key, kind, chunk| {
        let mut url = Url::parse("https://www.mediafire.com/api/1.5/folder/get_content.php")?;
        url.query_pairs_mut()
            .append_pair("folder_key", key)
            .append_pair("content_type", kind)
            .append_pair("chunk", &chunk.to_string())
            .append_pair("response_format", "json");
        let response: FolderResult =
            serde_json::from_str(&document(&url, cancelled, proxy, true)?)?;
        response
            .response
            .folder_content
            .filter(|_| response.response.result == "Success")
            .ok_or_else(|| {
                "MediaFire could not list the folder. Check that the link is public.".into()
            })
    })
}

fn enumerate(
    root: &str,
    mut fetch: impl FnMut(&str, &str, u32) -> Result<FolderContent>,
) -> Result<Vec<(String, Url)>> {
    let mut folders = VecDeque::from([root.to_owned()]);
    let mut visited = HashSet::new();
    let mut seen_files = HashSet::new();
    let mut files = Vec::new();
    while let Some(key) = folders.pop_front() {
        if !visited.insert(key.clone()) {
            continue;
        }
        for kind in ["files", "folders"] {
            for chunk in 1.. {
                let content = fetch(&key, kind, chunk)?;
                for file in content.files {
                    if valid_key(&file.quickkey) && seen_files.insert(file.quickkey.clone()) {
                        let mut url = Url::parse("https://www.mediafire.com/file/").unwrap();
                        url.path_segments_mut()
                            .unwrap()
                            .pop_if_empty()
                            .push(&file.quickkey)
                            .push(&file.filename)
                            .push("file");
                        files.push((file.filename, url));
                    }
                }
                folders.extend(
                    content
                        .folders
                        .into_iter()
                        .map(|folder| folder.folderkey)
                        .filter(|key| valid_key(key)),
                );
                if content.more_chunks != "yes" {
                    break;
                }
            }
        }
    }
    if files.is_empty() {
        return Err("No public files were found in this MediaFire folder".into());
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_metadata_failure_is_returned_to_the_download_queue() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 2048];
            stream.read(&mut request).unwrap();
            stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        let url = Url::parse(&format!("http://{address}/file")).unwrap();
        let error = document(&url, &AtomicBool::new(false), None, false).unwrap_err();
        assert!(crate::direct::Failure::new(error.as_ref(), false).retryable);
        server.join().unwrap();
    }

    #[test]
    fn reads_the_public_button_and_ignores_other_links() {
        let html = r#"<a id="downloadButton" href="https://evil.example/a">Ad</a>
            <a href="https://download123.mediafire.com/a/report+one.zip?x=1&amp;y=2" id='downloadButton'>Download now</a>"#;
        let link = download_button(html).unwrap().unwrap();
        assert_eq!(
            link.as_str(),
            "https://download123.mediafire.com/a/report+one.zip?x=1&y=2"
        );
        assert!(
            download_button("<a href='https://download.mediafire.com/file'>Ad</a>")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn follows_folder_pages_and_deduplicates_files_and_subfolders() {
        let source = Url::parse("https://www.mediafire.com/folder/key/Test#branch").unwrap();
        let Some(Share::Folder(root)) = share(&source) else {
            panic!("Expected a folder share");
        };
        let files = enumerate(root, |key, kind, chunk| {
            let json = match (key, kind, chunk) {
                ("branch", "files", 1) => {
                    r#"{"files":[{"quickkey":"one","filename":"file #1.txt"}],"more_chunks":"yes"}"#
                }
                ("branch", "files", 2) => {
                    r#"{"files":[{"quickkey":"one","filename":"file #1.txt"}],"more_chunks":"no"}"#
                }
                ("branch", "folders", 1) => {
                    r#"{"folders":[{"folderkey":"child"}],"more_chunks":"no"}"#
                }
                ("child", "files", 1) => {
                    r#"{"files":[{"quickkey":"two","filename":"file #2.txt"}],"more_chunks":"no"}"#
                }
                ("child", "folders", 1) => {
                    r#"{"folders":[{"folderkey":"branch"}],"more_chunks":"no"}"#
                }
                _ => panic!("Unexpected folder query: {key} {kind} {chunk}"),
            };
            Ok(serde_json::from_str(json)?)
        })
        .unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(
            files[0].1.as_str(),
            "https://www.mediafire.com/file/one/file%20%231.txt/file"
        );
        assert_eq!(files[1].0, "file #2.txt");
    }
}
