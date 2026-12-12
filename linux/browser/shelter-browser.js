const browserAPI = globalThis.browser ?? chrome;
const host = "io.github.tpch01.shelter";
const sendLink = "send-link-to-shelter";

browserAPI.runtime.onInstalled.addListener(() => {
  browserAPI.contextMenus.create({
    id: sendLink,
    title: "Download with Shelter",
    contexts: ["link"],
  });
});

browserAPI.contextMenus.onClicked.addListener((info, tab) => {
  if (info.menuItemId === sendLink) {
    send(info.linkUrl, tab);
  }
});

browserAPI.action.onClicked.addListener((tab) => send(tab.url, tab));

browserAPI.downloads.onCreated.addListener((download) => {
  if (!download.url || !/^https?:/i.test(download.url)) return;
  void handoffDownload(download);
});

async function handoffDownload(download) {
  try {
    await browserAPI.downloads.pause(download.id);
  } catch {
    // The download may already have completed or the browser may not support pausing it.
  }

  let cookies = [];
  try {
    cookies = await browserAPI.cookies.getAll({ url: download.url });
  } catch {
    // The browser may deny cookie access for this URL.
  }
  const values = [];
  if (download.referrer) values.push(`Referer: ${download.referrer}`);
  values.push(`User-Agent: ${navigator.userAgent}`);
  if (cookies.length) {
    values.push(`Cookie: ${cookies.map(({ name, value }) => `${name}=${value}`).join("; ")}`);
  }
  const headers = values.length ? values.join("\n") : undefined;
  try {
    const reply = await browserAPI.runtime.sendNativeMessage(host, {
      url: download.url,
      ...(headers ? { headers } : {}),
      request_id: crypto.randomUUID(),
    });
    if (reply.status === "ok") {
      await browserAPI.downloads.cancel(download.id);
      return;
    }
  } catch {
    // Keep the browser's download as the fallback when Shelter is unavailable.
  }

  try {
    await browserAPI.downloads.resume(download.id);
  } catch {
    // A completed or interrupted browser download cannot be resumed.
  }
}

async function send(url, tab) {
  if (!url || !/^(https?:|magnet:)/i.test(url)) {
    await badge(tab, "!", "Choose a web link or magnet link");
    return;
  }

  try {
    const mediaFormat = isKnownMediaURL(url) ? "best" : undefined;
    const reply = await browserAPI.runtime.sendNativeMessage(host, {
      url,
      ...(mediaFormat ? { media_format: mediaFormat } : {}),
      request_id: crypto.randomUUID(),
    });
    if (reply.status === "ok") {
      await badge(tab, "✓", "Added to Shelter");
    } else {
      await badge(tab, "!", reply.error ?? "Shelter could not add this link");
    }
  } catch {
    await badge(tab, "!", "Register the Shelter browser connection");
  }
}

function isKnownMediaURL(value) {
  const host = new URL(value).hostname.toLowerCase();
  return [
    "youtube.com", "youtu.be", "instagram.com", "tiktok.com", "twitter.com",
    "x.com", "facebook.com", "fb.watch", "pinterest.com", "pin.it", "vimeo.com",
    "dailymotion.com", "reddit.com", "threads.net", "soundcloud.com", "twitch.tv",
  ].some((domain) => host === domain || host.endsWith(`.${domain}`));
}

async function badge(tab, text, title) {
  if (Number.isInteger(tab?.id)) {
    await Promise.allSettled([
      browserAPI.action.setBadgeText({ tabId: tab.id, text }),
      browserAPI.action.setTitle({ tabId: tab.id, title }),
    ]);
  }
}
