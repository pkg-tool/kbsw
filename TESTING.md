# Проверка kbd53

## Automated releases

[Build and release](.github/workflows/release.yml) runs on branch pushes and pull requests.
Ubuntu 24.04 builds and tests the Debian package, portable archive and source bundle.
An Intel Mac builds Apple Silicon and Universal packages with Xcode.
The job mounts both compressed DMGs read-only, checks the signatures,
compares the apps with the ZIPs and runs both Universal executables with
`--version`. It validates the arm64 binaries without executing them.
Running the arm64 build requires Apple Silicon. Interactive keyboard input
and macOS permission prompts still need a desktop test.

After both jobs pass on the current tip of `pkg-tool/kbsw` master, GitHub Actions publishes the
stable version from `[workspace.package]` in `Cargo.toml`. Keep `Cargo.lock`
in sync when changing versions. No manual tag, upload or personal token is required.
Only the release job receives write access. It checks GitHub's SHA-256 digests
for all seven packages and `SHA256SUMS` before making the draft public.
Repeating a build preserves the published files. A later successful run can
finish an interrupted draft owned by the workflow.

Add the English highlights for a version to `releases/<version>.md` (for example
[`releases/9.3.0.md`](releases/9.3.0.md)). The publisher appends versioned links
to all downloads, the installation guide and macOS permission notes. If the file
is missing, the release still ships with the download and installation details.

Run `python3 tests/test_release.py` with Python 3.11+ to test publication offline.
On macOS, `make macos-dmg MACOS_ARCH=arm64` builds an Apple Silicon image.
Use `make macos-dmg` for Universal. The app has an ad hoc signature and no
Developer ID or Apple notarization.

## Перед сборкой

Работайте из корня проекта. Сборка и обычные тесты проходят с Rust 1.85 и новее. Для полного прогона нужны зависимости из [README](README.md), Clippy и rustfmt. Если утилита cargo-mutants ещё не установлена, выполните `make install-mutants`. Эта цель собирает версию 27.1.0 в `target/tools` и требует Rust 1.88 или новее. Для самой программы утилита не нужна.

```sh
make verify
make package PLATFORM=linux LINUX_GLIBC=2.39
make check-package PLATFORM=linux
```

`make verify` запускает Clippy с запретом предупреждений, тесты всего проекта, мутационную проверку ядра и rustfmt. Для быстрого прогона без мутаций есть `make test`. Тестам службы нужны локальные Unix-сокеты.

Пример выше рассчитан на Linux с установленными Zig и cargo-zigbuild. При нативной сборке можно убрать `LINUX_GLIBC=2.39`. Для проверки Mac см. [отдельный раздел](#проверка-macos).

Для `make check-package` в Linux нужны установленные зависимости из поля Depends пакета, `fakeroot` и `desktop-file-utils`. Используйте обычную учётную запись без sudo. Скрипт проверяет контрольные суммы, состав пакетов, уведомления о лицензиях, отсутствие домашнего пути в исполняемых файлах, ярлык приложения и словари. Для проверки установки и удаления он создаёт отдельную базу dpkg и временное дерево файлов. Если нужно проверить обновление, передайте путь к предыдущей доверенной сборке в `KBD_TEST_PREVIOUS_DEB`. Эта проверка не меняет группы пользователя, права устройств или рабочий стол.

Для проверки повторяемости распакуйте `dist/kbd53-9.3.0-source.tar.gz` в пустую папку. Выполните в ней `make package` с теми же параметрами `PLATFORM`, `LINUX_GLIBC` и `MACOS_ARCH` и сравните `dist/SHA256SUMS` с исходным файлом. Используйте одинаковые версии компилятора, системных библиотек и упаковщиков. Для разных копий Git задайте одно значение `SOURCE_DATE_EPOCH`. Чтобы проверить сборку без сети, повторите `make package-offline` в том же дереве. Для готового внешнего кеша архивов словарей есть `scripts/package-linux.sh --cache КАТАЛОГ` после `make release`.

### Что дал cargo-mutants

[cargo-mutants](https://github.com/sourcefrog/cargo-mutants) вносит по одному изменению в копию программы и запускает тесты. Если они остаются зелёными, стоит проверить, меняется ли поведение и почему тест этого не заметил.

Первые два прогона охватывали одни и те же три файла, `buffer.rs`, `detector.rs` и `rules.rs`. Полная проверка охватывает весь `kbd53-core`.

| Прогон | Всего изменений | Тесты обнаружили | Пропустили | Не собралось | Тайм-ауты |
| --- | ---: | ---: | ---: | ---: | ---: |
| Три файла, исходные тесты | 145 | 112 | 25 | 8 | 0 |
| Те же три файла, ещё семь тестов | 145 | 132 | 5 | 8 | 0 |
| Всё ядро до добавления кругового режима | 249 | 233 | 0 | 16 | 0 |
| Круговой режим, только `rules.rs` до теста границ слова | 132 | 114 | 6 | 12 | 0 |
| Всё ядро с круговым режимом и тестом границ | 275 | 251 | 0 | 24 | 0 |
| Обработка клавиш Mac до проверки повторного Shift | 61 | 54 | 3 | 4 | 0 |
| Те же клавиши с проверкой повторного Shift | 61 | 57 | 0 | 4 | 0 |

Инструмент выявил пробелы в тестах. Например, тесты допускали замену `>` на `>=` при проверке паузы между нажатиями. Теперь проверяется Backspace точно на границе тайм-аута и после неё. Добавлены проверки переноса пунктуации между `us` и `ru+mac`, ручной замены только хвоста `test,qzz`, неоднозначных слов и коротких частей фразы. Часть оставшихся изменений давала тот же результат на эквивалентных ветках. Избыточные условия упростили.

При добавлении кругового режима модульные тесты пропустили шесть изменений в `cycle_word_units`. Теперь они проверяют точный диапазон клавиш для `qz,zx`, `test,qzz` и `qzz,vbh`, включая пробелы, и каждый вариант на трёх раскладках. В статистику мутаций ядра не входят служба, графический интерфейс и взаимодействие с композитором.

Службу и настройки проверяли отдельно. В первом прогоне 12 изменений прошли незамеченными. В тесты добавлены команды через Unix-сокет, проверка доступности действий в меню и отмена последнего шага в очереди на трёх раскладках. В итоговом прогоне на изменённых строках обнаружены все 66 собравшихся вариантов, ещё 5 не скомпилировались.

Для macOS инструмент выявил три незамеченных изменения в обработке Shift. Если устройство сообщает только общий флаг, при повторном нажатии нужно различать нажатие и отпускание той же клавиши. Добавленный тест проверяет обе стороны клавиатуры и немедленное повторное нажатие. Эти тесты выполняются и в Linux.

Mutation testing for selected text revealed gaps around interrupted touchpad
taps, focus changes during Caps Lock, the zero-Backspace guard and selection
offsets far into a document. The targeted Linux run for changes in `rules.rs`,
`pipeline.rs`, `pipeline/edit.rs` and macOS `desktop.rs` caught 85 of 91 mutations.
Four failed to compile. Two survived in the native macOS observer, which Linux
test binaries exclude. The focus guard and UTF-16 range checks run on both systems.

```sh
make mutants
./scripts/test-mutants.sh -p kbd53-core -f crates/kbd53-core/src/rules.rs
./scripts/test-mutants.sh -p kbd53-macos -f crates/kbd53-macos/src/keys.rs
```

Для проверки изменений службы и настроек относительно последнего коммита выполните в рабочем дереве с изменёнными файлами

```sh
mkdir -p target/verification
git diff HEAD -- crates/kbd53-app/src crates/kbd53-config/src > target/verification/app.diff
./scripts/test-mutants.sh -p kbd53-app -p kbd53-config --in-diff target/verification/app.diff
```

По умолчанию проверяется весь пакет `kbd53-core` без исключений. Параметры передаются напрямую в cargo-mutants, поэтому при уточнении области укажите пакет явно. При необходимости задайте `CARGO_MUTANTS_JOBS=3`. Скрипт использует временный домашний каталог и убирает переменные рабочего стола. Подробности последнего прогона находятся в `target/verification/mutants.out/`, включая `missed.txt`, `caught.txt`, `unviable.txt`, `timeout.txt` и `outcomes.json`.

## Проверка macOS

Для сборки и проверки на Linux нужны инструменты и локальный SDK из [README](README.md). При наличии кеша Cargo и словарей можно собрать оба пакета за один проход

```sh
make package-offline PLATFORM=all LINUX_GLIBC=2.39
make check-package PLATFORM=all
```

Команда `make check-macos` проверяет ZIP отдельно. Для пакета одной архитектуры передайте тот же `MACOS_ARCH=arm64` или `MACOS_ARCH=x86_64`, что при сборке.

1. `scripts/test-macos.py` проверяет структуру ZIP и права файлов, Info.plist, значок, лицензии и словари. Для исполняемых файлов сверяет архитектуры Mach-O, допустимые системные библиотеки, версию ОС, страницы CodeDirectory, связь с Info.plist и CodeResources и хеши вложенных ресурсов. [Формат хешей описан Apple](https://developer.apple.com/documentation/technotes/tn3126-inside-code-signing-hashes). Эти проверки выявляют повреждённую упаковку. Для подтверждения происхождения нужен доверенный источник контрольных сумм.
2. `cargo test --locked -p kbd53-macos` проверяет таблицу физических клавиш, преобразование карт, обработку модификаторов, ограничения автозапуска и сценарий ввода с настоящей логикой службы и имитацией рабочего стола. Сценарий охватывает запуск с выбранным IME, двойной Shift, отмену, F12 и F15, пробел после автоисправления, защищённое поле и остановку. На Mac с графическим сеансом дополнительно проверяются события Quartz в памяти без их отправки.
3. Только на Mac `make check-macos` также вызывает `scripts/test-macos-native.sh`. Он распаковывает доверенный архив во временную папку, выполняет `codesign --verify --deep --strict`, проверяет Info.plist через `plutil`, запускает `--version` для обоих файлов на совместимом процессоре. Доступ к клавиатуре для этого не нужен.

Для проверки компиляции тестов из Linux без попытки исполнить Mach-O

```sh
for target in aarch64-apple-darwin x86_64-apple-darwin; do
  (
    source scripts/macos-env.sh
    macos_env "$target"
    cargo clippy --locked --workspace --all-targets --target "$target" -- -D warnings
    cargo test --locked --workspace --target "$target" --no-run
  )
done
```

### Ручная проверка на Mac

Проведите её на Mac в отдельном профиле с пустым документом. Проверка структуры пакета на Linux не охватывает реальные разрешения, меню и доставку событий в приложения macOS.

1. Перенесите `kbd53.app` в «Программы» и откройте его. Без разрешений служба должна оставаться выключенной. Разрешите мониторинг ввода и универсальный доступ. Если система требует, перезапустите приложение.
2. С раскладками ABC и Русская наберите в поле проверки `ghbdtn` и пробел. Должно получиться `привет `, текущая раскладка — русская. В TextEdit выполните обратное преобразование `руддщ ` в `hello `.
3. Включите круговой режим и отключите автоисправление. Исправьте слово двойным левым Shift трижды, затем отмените последний шаг двойным правым Shift. Повторите с F12 и доступной F15. Проверьте текст, пробелы и активную раскладку.
4. Переместите курсор, смените приложение, затем проверьте паузу и тестовое поле пароля с вымышленным текстом. Прошлое слово должно быть забыто. Убедитесь, что после выхода из режима IME можно снова исправлять обычные слова.
5. Закройте окно, откройте его через значок в строке меню и из Finder. Проверьте остановку и повторный запуск, сохранение настроек и отсутствие второго экземпляра. Проверьте запуск при входе и его отключение. После команды **Завершить kbd53** сокет службы должен исчезнуть.

## Проверка словарей пакета

```sh
mkdir -p target/verification/dict-test
dpkg-deb -x dist/kbd53_9.3.0_amd64.deb target/verification/dict-test
KBD53_TEST_DICTS="$PWD/target/verification/dict-test/usr/share/kbd53/dicts" \
  cargo test --locked -p kbd53-app --test real_words -- --nocapture
```

На картах `us` и `ru+mac` тест воспроизводит физические нажатия для слов в обе стороны. Он проверяет ручную замену, полный круг до исходного текста, автоисправление и сохранение правильно набранного текста. Для каждого слова повторяет эти проверки без знаков препинания и с запятой, точкой, восклицательным и вопросительным знаками. Сводка в терминале относится к словам из встроенных списков длиной от трёх букв без знаков препинания. Это регрессионный набор, оценить точность на произвольном тексте по нему нельзя.

## Настройка прав

После `make release` запустите `scripts/test-permissions.sh` без sudo. Для сборки с Zig передайте путь `scripts/test-permissions.sh target/x86_64-unknown-linux-gnu/release/kbd53`. Нужен Bubblewrap. У теста собственные `/etc` и `/dev`. Он проверяет содержимое и режим доступа правила udev, повторную настройку до следующего входа и отказ от замены изменённого правила. Запросы к `sudo` и `id` обрабатывают тестовые команды. Группы пользователя, реальные модули ядра и устройства остаются без изменений.

## Проверка готового приложения в Linux

Скрипт распаковывает пакет без установки в систему. Нужен Linux с пользовательскими пространствами имён, Bubblewrap, GCC, D-Bus, Python 3 с dbus и PyGObject, зависимости пакета и утилиты XKB. Запускайте без sudo.

- Для Wayland используются GNOME Shell 46 или 50 с виртуальным монитором, GJS, GTK 4 и каталог сборки Chromium с файлом `chrome` или `chromium`.
- Для X11 нужны Xvfb, xauth, xdpyinfo, setxkbmap, libXtst, GTK 3 и Ayatana AppIndicator с привязками для Python. Переменная `KBD_TEST_XVFB` позволяет задать путь к Xvfb.

```sh
KBD_TEST_BROWSER=/path/to/chromium scripts/test-desktop.sh wayland
KBD_TEST_BROWSER=/path/to/chromium scripts/test-desktop.sh wayland-ibus
KBD_TEST_BROWSER=/path/to/chromium scripts/test-desktop.sh wayland-x11
scripts/test-desktop.sh x11
KBD_TEST_PACKAGE="$PWD/dist/kbd53-9.3.0-linux-x86_64.tar.gz" \
  KBD_TEST_BROWSER=/path/to/chromium scripts/test-desktop.sh wayland
```

`wayland-ibus` lets the private GNOME Shell start IBus and Xwayland with the
kbd53 extension disabled. It requires `ibus`, `ibus-daemon` and `Xwayland`.
The regular `wayland` session runs with the extension and no X server. Both
check the two XKB sources in native Wayland Chromium, including Caps Lock,
double Shift, automatic correction, Tab, Shift+Tab and Enter.
The IBus suite also checks GTK 4 in both selection directions. Its private
GTK process uses AT-SPI for versions that return an empty reverse selection.
`wayland-x11` runs Chromium through Xwayland with the extension enabled.
Install `at-spi2-core` for the GTK desktop fixtures. Their accessibility bus
starts inside the test session. The X11 suite uses GTK 3 with Python bindings
and the Wayland suite uses GTK 4.

The selection tests replace a word in the middle of a sentence using the
keyboard, a double-click and a drag. They check the surrounding text, case,
the number of injected keys, the active layout, cycling, undo and stale
selections after a click or navigation. The GNOME test also verifies that
another session client cannot request the selection. X11 uses a prefilled
GTK field, checks that CLIPBOARD is intact and rejects stale PRIMARY, hidden
and oversized selections. A separate GTK process stops responding during a
read-only selection to test the AT-SPI timeout. Other tests change focus
without typing, wait beyond the phrase timeout and switch documents inside
one GTK text view.

По умолчанию выбирается `.deb` для версии из Cargo.toml. В его сеансе файлы видны под `/usr`, включая системное расширение GNOME. Архив виден под `/opt/kbd53`, и расширение устанавливается в одноразовый профиль. Проверяются обновление пути автозапуска, переход на системную копию и отключение расширения. Можно выбрать любой из этих двух пакетов и для X11.

В каждом сеансе свои домашний каталог, D-Bus, экран, устройства ввода и состояние блокировки. Доступа к сети, обычному профилю браузера и физической клавиатуре нет. Программа работает со специально созданными каналами вместо evdev и uinput. Тестовый адаптер из `tests/desktop/devices.c` отвечает на запросы устройств. Синтетические события проходят через Clutter либо XTest. Браузер запускается внутри Bubblewrap с отключённой внутренней песочницей и открывает только локальную тестовую страницу. Скрипты из `tests/desktop` предназначены для запуска через `scripts/test-desktop.sh`.

У виртуальной клавиатуры заданы одновременно признаки клавиатуры и мыши в udev, оси REL_X и REL_Y, а также путь виртуального устройства в sysfs. Так воспроизводится классификация совмещённого устройства Kanata. Если фильтр отбросит его как игровую мышь, тесты не получат ни одного слова.

В Chromium сверяются фактическое содержимое поля и текущая раскладка, включая быстрый набор, перекрывающиеся клавиши, горячие клавиши и клики по меню GNOME. В GTK проверяется защищённое поле. В X11 проверяются три окна, переключение групп XKB, блокировка сеанса и команды меню через тестовый StatusNotifierWatcher.

Для режима **Раскладки по кругу** проверяются переключатель в окне, сохранение выбора после перезапуска, быстрая остановка и повторный запуск из одного окна, несколько двойных Shift подряд, продолжение через меню GNOME и отмена последнего шага. На X11 дополнительно проверяются повторный Pause, исправление после автозамены и F12 на трёх раскладках `us → de → ru → us`. Тест проверяет и текст, и активную группу, даже если на соседних шагах текст одинаков.

Путь к журналам печатается перед запуском. В `results/result.log` записан итог каждого сценария, в `results/package.sha256` — контрольная сумма пакета. Для GNOME сохраняются снимки экрана. Этот прогон не проверяет реальные устройства, изменение прав через udev и особенности конкретного рабочего стола пользователя.
