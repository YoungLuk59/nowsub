const params = new URLSearchParams(location.search);
if (params.has('api') || params.has('port')) {
  location.replace('/s/' + location.search);
} else {
  const download = document.querySelector('[data-download]');
  if (download) {
    fetch('/version.json', { cache: 'no-cache' })
      .then(response => response.ok ? response.json() : null)
      .then(release => {
        if (!/^\d+\.\d+\.\d+$/.test(release?.version) || !release?.installer?.url) return;
        const url = new URL(release.installer.url);
        if (url.protocol !== 'https:' || !url.pathname.endsWith(`/NowSub-v${release.version}-setup.exe`)) return;
        download.href = url.href;
        download.textContent = `下载 Windows 安装版 · v${release.version}`;
        download.hidden = false;
      })
      .catch(() => {});
  }
}
