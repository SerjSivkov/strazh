# ADR-0012: Person identity — неизвестные лица, слияние силуэтов и корректировка

## Контекст

Сейчас `sub_label` события выставляется только если эмбеддинг совпал с
обученной личностью в `FaceLibrary` (в `faces.db`). Если лицо
новое — `sub_label = null`, а событие «person» висит без идентичности.
Нужно:

1. автоматически создавать уникальную запись Person для неизвестного лица;
2. объединять события с одинаковым силуэтом (embedding) под одним Person;
3. показывать отдельный блок в UI: все зарегистрированные и «нет» (неизвестные) персоны;
4. вручную добавлять/удалять события Person для корректировки ошибок детекции.

## Решение

Новые таблицы в **том же** SQLite (`frigate.db`), что и события:

```sql
CREATE TABLE persons (
  id TEXT PRIMARY KEY,            -- p_<ulid>
  name TEXT NOT NULL,             -- "Unknown 1" или имя пользователя
  known INTEGER NOT NULL DEFAULT 0,
  created_at REAL NOT NULL
);
CREATE TABLE person_embeddings (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  person_id TEXT NOT NULL REFERENCES persons(id),
  embedding BLOB NOT NULL,
  event_id TEXT,                  -- событие, из которого получен силуэт
  created_at REAL NOT NULL
);
CREATE TABLE event_persons (
  event_id TEXT NOT NULL,
  person_id TEXT NOT NULL,
  PRIMARY KEY (event_id, person_id)
);
```

- **`known=0`** — автосозданная персона («неизвестная»), `known=1` — после
  подтверждения/переименования пользователем.
- Имя автосозданной персоны: `Unknown N` (N = count + 1).
- При детекции лица:
  - ближайший `person_embeddings` с distance ≤ `recognition_threshold` →
    связать событие с этим Person;
  - иначе → создать Person (`known=0`), вставить embedding, связать.
- Связь «событие ↔ Person» — через `event_persons`, поэтому одно событие
  может содержать несколько лиц, а одна персона — много событий.
- `events.sub_label` по-прежнему выставляется для **known** персон
  (совместимость с MQTT/Frigate API).
- Ручные операции: `POST /api/persons/{id}/events` (add),
  `DELETE /api/persons/{id}/events/{event_id}` (remove),
  `PATCH /api/persons/{id}` (rename/known).
- UI: отдельный пункт меню «Персоны» со списком known/unknown, карточкой
  персоны (эмбеддинги, список событий) и кнопками корректировки.

## Последствия

- Person identity хранится рядом с событиями — не нужно синхронизировать
  два SQLite-файла (`faces.db` и `frigate.db`).
- Старый `FaceLibrary` (из `faces.db`) остаётся как источник **обученный**
  лиц; при совпадении создаёт `known=1` Person.
- Уникальность обеспечивается ULID `p_<...>`; имя «Unknown N»
  может повторяться при переименовании — это допустимо (идентификатор — id).
- Пользователь видит все найденные силуэты, может подтвердить/переименовать
  и вручную исправить ошибочную привязку.

## Альтернативы

- Хранить person в `faces.db` — потребовал бы две БД и синхронизацию.
- Использовать `sub_label` как identity — нельзя: строка, нет истории
  эмбеддингов и ручной корректировки.
- Авто-объединение по Jaccard пересечению event id — привязано к времени,
  хуже, чем embedding distance.
