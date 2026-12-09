async function showDeviceSelector(requiresToken) {
  const messages = {
    en: ["Audio output", "Control token", "The output could not be saved.", "Saved for the next stream."],
    fr: ["Sortie audio", "Jeton de contrôle", "La sortie n’a pas pu être enregistrée.", "Sortie enregistrée pour le prochain flux."],
    de: ["Audioausgang", "Steuerungstoken", "Der Ausgang konnte nicht gespeichert werden.", "Ausgang für den nächsten Stream gespeichert."],
    el: ["Έξοδος ήχου", "Διακριτικό ελέγχου", "Δεν ήταν δυνατή η αποθήκευση της εξόδου.", "Η έξοδος αποθηκεύτηκε για την επόμενη ροή."],
    es: ["Salida de audio", "Token de control", "No se ha podido guardar la salida.", "Salida guardada para la próxima transmisión."],
    hu: ["Hangkimenet", "Vezérlési token", "A kimenet mentése nem sikerült.", "A kimenet mentve a következő adatfolyamhoz."],
    it: ["Uscita audio", "Token di controllo", "Non è stato possibile salvare l’uscita.", "Uscita salvata per il prossimo flusso."],
    ja: ["音声出力", "制御トークン", "出力を保存できませんでした。", "次のストリームの出力を保存しました。"],
    ko: ["오디오 출력", "제어 토큰", "출력을 저장하지 못했습니다.", "다음 스트림에 사용할 출력을 저장했습니다."],
    nb: ["Lydutgang", "Kontrolltoken", "Lydutgangen kunne ikke lagres.", "Lydutgangen er lagret for neste strøm."],
    nl: ["Audio-uitgang", "Bedieningstoken", "De uitgang kon niet worden opgeslagen.", "Uitgang opgeslagen voor de volgende stream."],
    pl: ["Wyjście audio", "Token sterowania", "Nie udało się zapisać wyjścia.", "Zapisano wyjście dla następnego strumienia."],
    ro: ["Ieșire audio", "Token de control", "Ieșirea nu a putut fi salvată.", "Ieșirea a fost salvată pentru următorul flux."],
    ru: ["Аудиовыход", "Токен управления", "Не удалось сохранить выход.", "Выход сохранён для следующего потока."],
    sv: ["Ljudutgång", "Styrtoken", "Det gick inte att spara utgången.", "Utgången har sparats för nästa ström."],
    tr: ["Ses çıkışı", "Denetim belirteci", "Çıkış kaydedilemedi.", "Çıkış bir sonraki akış için kaydedildi."],
    uk: ["Аудіовихід", "Токен керування", "Не вдалося зберегти вихід.", "Вихід збережено для наступного потоку."],
    vi: ["Đầu ra âm thanh", "Mã điều khiển", "Không thể lưu đầu ra.", "Đã lưu đầu ra cho luồng tiếp theo."],
    zh: ["音频输出", "控制令牌", "无法保存输出。", "已为下一个音频流保存输出。"],
    "zh-Hant": ["音訊輸出", "控制權杖", "無法儲存輸出。", "已為下一個音訊串流儲存輸出。"],
  };
  const locale = new Intl.Locale(navigator.language);
  const language = locale.language === "zh" && locale.maximize().script === "Hant" ? "zh-Hant" : locale.language;
  const [label, tokenLabel, failure, success] = messages[language] || messages.en;
  const response = await fetch("/api/status");
  if (!response.ok) return;
  const state = await response.json();
  if (!state.available_devices?.length) return;
  const group = document.getElementById("device-choice");
  const select = group.querySelector("select");
  const result = group.querySelector("output");
  let saved = state.current_device;
  for (const name of new Set([saved, ...state.available_devices].filter(Boolean))) {
    select.add(new Option(name, name, false, name === saved));
  }
  group.lang = messages[language] ? language : "en";
  group.querySelector("label").textContent = label;
  const token = group.querySelector("input");
  if (requiresToken) {
    token.hidden = false;
    token.placeholder = tokenLabel;
    token.setAttribute("aria-label", tokenLabel);
  }
  select.addEventListener("change", async () => {
    const name = select.value;
    select.disabled = true;
    const headers = { "Content-Type": "application/json" };
    if (requiresToken) headers.Authorization = "Bearer " + token.value;
    try {
      const reply = await fetch("/api/device", { method: "POST", headers, body: JSON.stringify({ device: name }) });
      if (!reply.ok) throw new Error();
      saved = name;
      result.textContent = success;
    } catch {
      select.value = saved;
      result.textContent = failure;
    } finally {
      select.disabled = false;
    }
  });
  group.hidden = false;
  document.getElementById("device-current").hidden = true;
}
