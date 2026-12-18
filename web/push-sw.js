/* Notification delivery only. Deliberately no fetch listener or caches. */
self.addEventListener('install', event => event.waitUntil(self.skipWaiting()));
self.addEventListener('activate', event => event.waitUntil(self.clients.claim()));

const ticketOK = ticket => typeof ticket === 'string' && /^[a-f0-9]{64}$/.test(ticket);
const bodies = {
  ja: '新しいお知らせがあります',
  en: 'You have a new notification',
  ko: '새 알림이 있습니다',
  es: 'Tienes una notificación nueva',
  pt: 'Você tem uma nova notificação',
  zh: '有一条新通知',
};
self.addEventListener('push', event => {
  let ticket;
  try {
    const data = event.data?.json();
    if (data?.v === 1 && ticketOK(data.ticket)) ticket = data.ticket;
  } catch {}
  const lang = (self.navigator.language || 'en').toLowerCase();
  const body = /^zh-(tw|hk|mo|hant)/.test(lang) ? '有一則新通知' : bodies[lang.split('-')[0]] || bodies.en;
  // Always show a visible notification. Invalid payloads cannot control text,
  // images or navigation; they produce only the generic application prompt.
  event.waitUntil(self.registration.showNotification('Rondclave', {
    body, tag: ticket ? 'rclv-notice-'+ticket.slice(0,20) : 'rclv-notice',
    icon:'/icon-192.png', data:ticket ? {ticket} : {},
  }));
});
self.addEventListener('notificationclick', event => {
  event.notification.close();
  const ticket = event.notification.data?.ticket;
  const path = '/ui' + (ticketOK(ticket) ? '#push='+ticket : '');
  event.waitUntil((async () => {
    const clients = await self.clients.matchAll({type:'window',includeUncontrolled:true});
    for (const window of clients) {
      const url = new URL(window.url);
      if (url.origin!==self.location.origin || !['/','/ui'].includes(url.pathname)) continue;
      if (ticketOK(ticket)) window.postMessage({type:'rclv.push.open',ticket});
      await window.focus();
      return;
    }
    await self.clients.openWindow(path);
  })());
});
