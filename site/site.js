for (const group of document.querySelectorAll('[data-tabs]')) {
  const tablist = group.querySelector('[role="tablist"]');
  const tabs = Array.from(tablist.querySelectorAll('[role="tab"]'));
  const panels = tabs.map((tab) => document.getElementById(tab.getAttribute('aria-controls')));

  function select(index, moveFocus = false) {
    tabs.forEach((tab, position) => {
      const active = position === index;
      tab.setAttribute('aria-selected', String(active));
      tab.tabIndex = active ? 0 : -1;
      panels[position].hidden = !active;
    });
    if (moveFocus) tabs[index].focus();
  }

  tabs.forEach((tab, index) => {
    tab.addEventListener('click', () => select(index));
    tab.addEventListener('keydown', (event) => {
      const next = {
        ArrowLeft: (index + tabs.length - 1) % tabs.length,
        ArrowRight: (index + 1) % tabs.length,
        Home: 0,
        End: tabs.length - 1,
      }[event.key];
      if (next === undefined) return;
      event.preventDefault();
      select(next, true);
    });
  });
  select(0);
  tablist.hidden = false;
  group.classList.add('ready');
}

// Add the public storefront URL when each listing is live.
const storeUrls = {
  ios: '',
  android: 'https://play.google.com/store/apps/details?id=dev.orochi.mobile',
};
// Use the localized artwork supplied by Apple and Google as-is.
const badgeLocale = document.documentElement.lang === 'ja' ? 'ja' : 'en';

for (const card of document.querySelectorAll('[data-store]')) {
  const platform = card.dataset.store;
  if (!storeUrls[platform]) continue;

  let url;
  try {
    url = new URL(storeUrls[platform]);
  } catch {
    continue;
  }
  const valid = platform === 'ios'
    ? url.origin === 'https://apps.apple.com' && /\/app\/(?:[^/]+\/)?id\d+\/?$/.test(url.pathname)
    : url.origin === 'https://play.google.com' && url.pathname === '/store/apps/details' &&
      url.searchParams.get('id') === 'dev.orochi.mobile';
  if (!valid) continue;

  const link = document.createElement('a');
  link.className = 'store-badge';
  link.href = url.href;
  const badge = document.createElement('img');
  badge.src = platform === 'ios'
    ? `assets/app-store-${badgeLocale}.svg`
    : `assets/google-play-${badgeLocale}.png`;
  badge.alt = card.dataset.storeLabel;
  link.append(badge);
  card.querySelector('.store-status').replaceWith(link);
}

document.querySelector('.locale')?.addEventListener('click', (event) => {
  if (location.hash) event.currentTarget.hash = location.hash;
});

function revealLinkedAnswer() {
  const target = document.getElementById(location.hash.slice(1));
  if (target?.matches('.faq details')) target.open = true;
}

revealLinkedAnswer();
window.addEventListener('hashchange', revealLinkedAnswer);

// Let narrow screens inspect the full-resolution desktop examples.
const viewer = document.createElement('dialog');
const closeViewer = document.createElement('button');
closeViewer.textContent = document.documentElement.lang === 'ja' ? '閉じる ×' : 'Close ×';
closeViewer.onclick = () => viewer.close();
viewer.append(closeViewer);
document.body.append(viewer);
for (const image of document.querySelectorAll('.demo-panel img')) {
  const zoom = document.createElement('button');
  zoom.className = 'zoom';
  zoom.setAttribute('aria-haspopup', 'dialog');
  zoom.setAttribute('aria-label', (document.documentElement.lang === 'ja' ? '拡大 ' : 'Enlarge ') + image.alt);
  image.replaceWith(zoom);
  zoom.append(image);
  zoom.onclick = () => {
    viewer.replaceChildren(closeViewer, image.cloneNode());
    viewer.setAttribute('aria-label', image.alt);
    viewer.showModal();
    viewer.scrollTo(0, 0);
  };
}

// Trigger short, one-shot sequences when the content first comes into view.
// Keyboard focus and deep links always have access to the complete content.
if ('IntersectionObserver' in window) {
  const entrances = new IntersectionObserver(entries => {
    for (const entry of entries) {
      if (!entry.isIntersecting) continue;
      entry.target.classList.add('in-view');
      entrances.unobserve(entry.target);
    }
  });
  document.querySelectorAll('.route-demo, .section h2, .tool-grid article, .build, .store')
    .forEach(element => entrances.observe(element));
}
