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

async function send(url, tab) {
  if (!url || !/^(https?:|magnet:)/i.test(url)) {
    await badge(tab, "!", "Choose a web link or magnet link");
    return;
  }

  try {
    const reply = await browserAPI.runtime.sendNativeMessage(host, {
      url,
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

async function badge(tab, text, title) {
  if (Number.isInteger(tab?.id)) {
    await Promise.allSettled([
      browserAPI.action.setBadgeText({ tabId: tab.id, text }),
      browserAPI.action.setTitle({ tabId: tab.id, title }),
    ]);
  }
}
