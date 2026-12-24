// Strazh UI localization (M19.1). Keeps a small typed dictionary for shell
// and common controls; page-specific texts fall back to Russian defaults.
const STRAZH_I18N = {
  ru: {
    'nav.dashboard': 'Камеры',
    'nav.events': 'События',
    'nav.recordings': 'Записи',
    'nav.multiview': 'Мультивью',
    'nav.persons': 'Персоны',
    'nav.timeline': 'Таймлайн',
    'nav.log': 'Логи',
    'nav.system': 'Система',
    'login.title': 'Вход в панель управления',
    'login.user': 'Логин',
    'login.password': 'Пароль',
    'login.submit': 'Войти',
    'login.error': 'Неверный логин или пароль',
    'login.in_progress': 'Вход…',
    'logout': 'Выйти',
    'theme.toggle': 'Переключить тему',
    'system.title': 'Система',
    'system.cameras': 'Камеры',
    'system.recording': 'Настройки записи на диск',
    'system.retention': 'Хранение архивов',
    'system.restart': 'Перезапустить Strazh',
    'system.users': 'Пользователи и доступ',
    'common.save': 'Сохранить',
    'common.cancel': 'Отмена',
    'common.no_data': 'Нет данных',
  },
  en: {
    'nav.dashboard': 'Cameras',
    'nav.events': 'Events',
    'nav.recordings': 'Recordings',
    'nav.multiview': 'Multiview',
    'nav.persons': 'Persons',
    'nav.timeline': 'Timeline',
    'nav.log': 'Logs',
    'nav.system': 'System',
    'login.title': 'Sign in to the control panel',
    'login.user': 'Login',
    'login.password': 'Password',
    'login.submit': 'Sign in',
    'login.error': 'Invalid login or password',
    'login.in_progress': 'Signing in…',
    'logout': 'Log out',
    'theme.toggle': 'Toggle theme',
    'system.title': 'System',
    'system.cameras': 'Cameras',
    'system.recording': 'Disk recording settings',
    'system.retention': 'Archive retention',
    'system.restart': 'Restart Strazh',
    'system.users': 'Users and access',
    'common.save': 'Save',
    'common.cancel': 'Cancel',
    'common.no_data': 'No data',
  },
};

let currentLang = localStorage.getItem('strazh-lang') || 'ru';
if (!STRAZH_I18N[currentLang]) currentLang = 'ru';

function t(key) {
  return (STRAZH_I18N[currentLang] || STRAZH_I18N.ru)[key]
    ?? STRAZH_I18N.ru[key]
    ?? key;
}

function setLang(lang) {
  if (!STRAZH_I18N[lang]) return;
  currentLang = lang;
  localStorage.setItem('strazh-lang', lang);
  document.documentElement.lang = lang;
  applyI18n();
}

function applyI18n() {
  document.querySelectorAll('[data-i18n]').forEach((el) => {
    el.textContent = t(el.dataset.i18n);
  });
  document.querySelectorAll('[data-i18n-placeholder]').forEach((el) => {
    el.setAttribute('placeholder', t(el.dataset.i18nPlaceholder));
  });
  const btn = document.getElementById('lang-toggle');
  if (btn) btn.textContent = currentLang === 'ru' ? 'EN' : 'RU';
}
