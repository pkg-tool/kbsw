//! Second, predeclared check set. Keep the text, ordering and labels fixed.
//! Deduplicate tokens case-insensitively within each language and omit those
//! in the original fixtures. Replay prose in both layouts and literals only
//! as written. Do not select or drop tokens based on dictionary membership.

pub(super) const PROSE: [&str; 2] = [
    "Could someone bring coffee and milk to the kitchen
     Our train leaves at seven so meet outside the station
     She wrote a short note about her trip last night
     After lunch call your brother and ask about dinner
     I left a blue jacket near the front door
     There are three small pictures above his desk
     If it rains again take an umbrella with you
     Can we move our meeting until next Thursday
     Please review these numbers before the report goes out
     A second monitor makes editing long documents easier
     Try closing all tabs then start the browser again
     The latest update fixed several problems with search
     When you press enter nothing happens on screen
     Send me a link once the new version is ready
     Sometimes both languages appear in a single paragraph
     The little dog stopped suddenly and looked around
     Nobody knows exactly where that road ends
     We should probably buy some fresh fruit tonight
     What would be the best time to visit
     Thanks for taking care of everything while I was away",
    "С добрым утром как ваши дела
     На улице прохладно возьми куртку с собой
     Через два часа поезд прибывает на станцию
     Когда освободишься позвони сестре пожалуйста
     Кажется я забыл ключи от квартиры
     Давайте встретимся около главного входа в парк
     У меня осталась только одна чашка кофе
     В прошлую пятницу весь день шёл дождь
     Кто сможет забрать заказ после обеда
     Новый документ открывается в соседнем окне
     Нажмите кнопку чтобы сохранить текущие настройки
     Последняя версия уже доступна для загрузки
     Пришлите ссылку когда закончите подготовку отчёта
     Иногда поиск возвращает слишком много результатов
     Сначала выберите нужный язык затем введите текст
     Наша команда работает над следующим выпуском
     Каждое утро дети идут в школу пешком
     Дома остались свежий хлеб сыр и молоко
     Вчера удалось найти очень удобное место
     Надеюсь скоро увидимся ещё раз",
];

pub(super) const PRESERVE: [&str; 2] = [
    "Grace Eleanor Mohamed Sophia Santiago Dublin Sheffield Copenhagen
     Firefox LibreOffice Debian JavaScript Dockerfile SQLite
     buildIndex get_user_name parseInt CACHE_DIR itemCount2 README.md
     test@example.net www.example.net https://docs.example.net/help
     /usr/local/bin archive.tar.gz demo-2026 12345 lib.rs a1b2c3
     ghjdthrf.log ghjuhfvvf_v2 hfcrkflrfDebug ghbvth24",
    "Василий Анна Николай Ольга Новосибирск Екатеринбург Казань Байкал
     Телеграм ВКонтакте Госуслуги Февраль Понедельник
     СписокЗаказов имяПоля отчёт_за_месяц переменная2
     библиотека.рф магазин.рф черновик-версия.рф
     цштвщц_тест ьуыыфпу42 лунищфкв.рф ещьщккщцДанные",
];
