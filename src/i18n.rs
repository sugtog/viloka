//! 英語表示用の診断文。ファイル名、変数名、単位など引数の内容は翻訳しない。

/// エラーの連鎖と複数行の読み込み警告は区切りを残す。
pub fn translated(text: &str) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    text.split('\n').map(line).collect::<Vec<_>>().join("\n")
}

fn line(mut s: &str) -> String {
    let mut result = String::new();
    loop {
        // 数式の断片や正規化式には ":" が含まれ得る。末尾の位置情報で区切る。
        if let Some(fragment) = s.strip_prefix("LaTeX 部分式 ")
            && let Some((fragment, tail)) = fragment.rsplit_once(" の位置 ")
            && let Some((position, reason)) = tail.split_once(": ")
            && position.parse::<usize>().is_ok()
        {
            result.push_str(&format!("LaTeX fragment {fragment}, position {position}: "));
            s = reason;
            continue;
        }
        if let Some(expression) = s.strip_prefix("正規化後の式 ")
            && let Some((expression, tail)) = expression.rsplit_once(": 位置 ")
            && let Some((position, reason)) = tail.split_once(": ")
            && position.parse::<usize>().is_ok()
        {
            result.push_str(&format!(
                "Normalized expression {expression}: Position {position}: "
            ));
            s = reason;
            continue;
        }
        // 切断理由は別の診断文。ファイル由来の引数と区別して訳す。
        if let Some(reason) = s.strip_prefix("切断中です  ") {
            result.push_str("Disconnected. ");
            s = reason;
            continue;
        }
        // データ名やパスにも ": " が入る。定型文の引数と分かったらそこで分割を止める。
        if let Some(message) = lookup(s) {
            result.push_str(&message);
            break;
        }
        let Some((context, rest)) = s.split_once(": ") else {
            result.push_str(s);
            break;
        };
        if let Some(name) = context.strip_prefix("変数 ") {
            // netCDF の読み込みエラーに付いた文脈でのみ「変数」を訳す。
            result.push_str("Variable ");
            result.push_str(name);
        } else if let Some(message) = lookup(context) {
            result.push_str(&message);
        } else {
            result.push_str(context);
        }
        result.push_str(": ");
        s = rest;
    }
    result
}

fn lookup(text: &str) -> Option<String> {
    if let Some(position) = text.strip_prefix("位置 ")
        && position.parse::<usize>().is_ok()
    {
        return Some(format!("Position {position}"));
    }
    // パーサーが要求する単一の区切り文字だけを診断として扱う。
    if let Some(c) = text.strip_suffix(" が必要です")
        && c.chars().count() == 1
        && c.is_ascii()
    {
        return Some(format!("Expected {c}"));
    }
    // GrADS の必須項目だけを対象にし、変数名を含む任意の文には適用しない。
    if let Some(key @ ("DSET" | "UNDEF" | "XDEF" | "YDEF" | "ZDEF" | "TDEF" | "VARS" | "ENDVARS")) =
        text.strip_suffix(" がありません")
    {
        return Some(format!("Missing {key}"));
    }
    // 変数名などが偶然ほかのエラーと同じ語尾でも、先頭の定型文を優先する。
    let has_context = text.contains(": ");
    let mut fallback = None;
    for &(ja, en) in MESSAGES
        .iter()
        .chain(crate::ssh::MESSAGES)
        .chain(crate::preset::MESSAGES)
        .chain(crate::units::MESSAGES)
        .chain(crate::calc::QUANTITY_MESSAGES)
        .chain(crate::export::MESSAGES)
        .chain(crate::app::DATA_MESSAGES)
        .chain(crate::export::data::MESSAGES)
        .chain(crate::export::data::netcdf::MESSAGES)
        .chain(crate::export::data::grib2::MESSAGES)
        .chain(crate::export::data::grads::MESSAGES)
    {
        if ja.starts_with("{}") {
            if !has_context && fallback.is_none() {
                fallback = translate(text, ja, en);
            }
        } else if let Some(message) = translate(text, ja, en) {
            return Some(message);
        }
        // 端末と図へ渡す過程で再度呼ばれても、英訳済みの引数を別の診断と解釈しない。
        if !en.starts_with("{}")
            && text.as_bytes().first() == en.as_bytes().first()
            && let Some(message) = translate(text, en, en)
        {
            return Some(message);
        }
    }
    fallback.or_else(|| {
        if !has_context && let Some(name) = text.strip_suffix(" が見つかりません") {
            return Some(format!("{name} not found"));
        }
        None
    })
}

/// 文全体が一致した場合だけ、{} に対応する値を元の順に差し込む。
fn translate(text: &str, ja: &str, en: &str) -> Option<String> {
    let Some((prefix, pattern)) = ja.split_once("{}") else {
        return (text == ja).then(|| en.to_owned());
    };
    let mut rest = text.strip_prefix(prefix)?;
    let mut segments = pattern.split("{}").peekable();
    let mut english = en.split("{}");
    let mut output = String::new();
    let mut before = prefix;
    while let Some(separator) = segments.next() {
        let value = if segments.peek().is_some() {
            let (value, tail) = rest.split_once(separator)?;
            rest = tail;
            value
        } else {
            rest.strip_suffix(separator)?
        };
        output.push_str(english.next()?);
        if before.ends_with("候補　") {
            // 選択肢は数値または日時。単位とデータ由来の文字列には触れない。
            output.push_str(&value.replace('、', ", "));
        } else {
            output.push_str(value);
        }
        before = separator;
    }
    output.push_str(english.next()?);
    Some(output)
}

#[rustfmt::skip]
const MESSAGES: &[(&str, &str)] = &[
    ("2 成分の格子・時刻・層・単位をそろえてください","Use two components with matching grids, times, levels and units"),
    ("計算した水平ベクトルは地図でのみ重ねられます","Calculated horizontal vectors require a map"),
    ("計算結果の参照元を確認してください", "Check the source fields for this calculation"),
    ("計算の段数が多すぎます。途中の結果を保存して開き直してください", "Too many operations. Save an intermediate result and reopen it to continue."),
    ("入力ファイルを確認してください。{}", "Check the input file: {}"),
    ("入力ファイルが置き換わりました。{}", "The input file was replaced: {}"),
    ("処理期間の開始時刻がありません", "The start of the input period is unavailable"),
    ("処理期間の終了時刻がありません", "The end of the input period is unavailable"),
    ("処理期間を確認してください", "Check the input period"),
    ("気候値参照系列に対象時刻がありません", "The reference series does not cover the requested times"),
    ("気候値の面がありません", "No climatology field is available"),
    ("メタデータ専用です", "This source contains only metadata"),
    ("風の格子が一致しません", "The wind grids do not match"),
    ("風の成分の単位が一致しません", "The wind components have different units"),
    ("解析の入力数が不正です", "The number of fields does not match the operation"),
    ("{} の座標が不正です", "Invalid coordinates on {}"),
    ("{} は静的な場です。気候値または偏差を計算するには元の時刻別データが必要です。", "{} has no time axis. Use the original time-dependent field to compute a climatology or anomaly."),
    ("計算と表示レイヤーの対応が不正です", "The calculation does not match the displayed layers"),
    ("{} はすでに集計した軸です", "{} has already been reduced"),
    ("別の Viloka が導入されています。設定を残すには --keep-data を指定してください。{}", "Another Viloka installation was found. Use --keep-data to keep settings. {}"),
    ("削除対象が変わりました。{}", "The item to remove changed. {}"),
    ("本人が所有する通常のファイルを確認してください。{}", "Check that you own this regular file and that it has no other hard links. {}"),
    ("GitHub の正式版を確認できません", "Could not check the latest release on GitHub"),
    ("この環境に対応する配布版がありません", "No release build is available for this system"),
    ("配布物をダウンロードできません", "Could not download the release"),
    ("ダウンロードしたファイルが公開された配布物と一致しません", "The download does not match the published release"),
    ("配布物を展開できません", "Could not unpack the release"),
    ("新しい Viloka の起動またはバージョン確認に失敗しました", "Could not run the new Viloka or verify its version"),
    ("Viloka の導入記録と実行ファイルが一致しません", "No matching Viloka installation record for this executable"),
    ("ほかの更新または削除が実行中です", "Another update or uninstall is in progress"),
    ("処理中に導入先のファイルが変更されました", "The installed files changed during the operation"),
    ("周期は時間間隔の2倍より長くしてください", "Use periods longer than twice the time step"),
    ("波長は格子間隔の2倍より長くしてください", "Use wavelengths longer than twice the grid spacing"),
    ("時系列には時刻軸が必要です", "A time series requires a time axis"),
    ("時系列の指定が範囲外です", "Time series coordinates are outside the domain"),
    ("時系列の平均範囲を確認してください", "Check the averaging bounds for the time series"),
    ("時間軸を表示している図は再生できません", "Playback is unavailable when time is a plot axis"),
    ("図が表示されてから操作してください", "Wait for the plot to appear"),
    ("値を調べた点を選んでください", "Inspect a point first"),
    ("秒数を指定してください", "Enter the duration in seconds"),
    ("倍率と加算値を数値で指定してください", "Enter a numeric multiplier and offset"),
    ("座標を指定してください。例　ts 135 35", "Enter coordinates, for example ts 135 35"),
    ("選択した図の表示期間を保てません。先に期間を変更してください", "The selected layers do not cover this period. Adjust the time range first."),
    // 入力と座標
    ("重ねる変数がありません。add でファイルを追加してください", "No matching variables. Use add to open another file."),
    ("対応する変数がありません。vars で一覧を確認してください", "No matching variables. Check vars."),
    ("{} の変数が見つかりません。data.toml の names または variables を確認してください", "No variables found in {}. Check names or variables in data.toml."),
    ("追加する変数またはパスを指定してください", "Enter a variable or a path to add"),
    ("指定した変数はすでに開いています", "The selected variables are already open"),
    ("追加できる変数がありません。", "No new variables found."),
    ("追加前の変数と座標を保持できません。元の入力を確認してください", "Cannot keep existing variables and coordinates. Check the original input."),
    ("変数 {} が見つかりません。", "Variable {} not found."),
    ("変数 {} がありません。vars で一覧を確認してください", "Variable {} not found. Check vars."),
    ("変数名を指定してください", "Enter a variable name"),
    ("先に解析または数式で計算してください", "Run an analysis or a formula first"),
    ("入力変数・定数・関数・予約名と重ならない変数名を指定してください（例 hadv）", "Use a valid name such as hadv. Avoid input variables, constants, functions and reserved names."),
    ("同じ変数を重複して指定できません", "Choose distinct variables"),
    ("同名の候補が複数あります。vars で選択してください", "Multiple variables share that name. Select one in vars."),
    ("vars で変数名と組み合わせを確認してください", "Check vars for available variables and combinations"),
    ("時系列では重ね描きできません", "Layers are unavailable on time series"),
    ("水平風は地図上で使えます", "Horizontal wind requires a map"),
    ("パスを指定して開いた図で add を使えます", "Use add on a plot opened from a file path"),
    ("等値線を重ねるには主変数を塗り分けにしてください", "Use a filled plot before adding contours"),
    ("塗り分けとは別の変数を等値線に選んでください", "Choose a different variable for contours"),
    ("ARCO-ERA5 の Zarr metadata", "ARCO-ERA5 Zarr metadata"),
    ("ERA5 の公開データを取得できません。", "Could not fetch public ERA5 data."),
    ("ERA5 の公開データを取得できません。{}", "Could not fetch public ERA5 data. {}"),
    ("ERA5 の公開データが HTTP {} を返しました", "The public ERA5 store returned HTTP {}"),
    ("ERA5 の取得データが空です", "The ERA5 response was empty"),
    ("ERA5 の圧縮ブロックが上限を超えました", "The compressed ERA5 block is too large"),
    ("ERA5 の取得データが上限を超えました", "The ERA5 response is too large"),
    ("ERA5 の Range GET が不完全です", "Incomplete ERA5 range response"),
    ("ERA5 の Range GET が不完全です。{}", "Incomplete ERA5 range response. {}"),
    ("HTTP Range が不正です", "Invalid HTTP range"),
    ("HTTP Content-Range が要求範囲と一致しません", "The HTTP Content-Range does not match the request"),
    ("HTTP Content-Length が不一致です", "Incorrect HTTP Content-Length"),
    ("HTTP Range GET が 206 以外を返しました ({})", "Expected HTTP 206 for the requested range, received {}"),
    ("HTTP GET が 200 以外を返しました ({})", "Expected HTTP 200, received {}"),
    ("キャッシュ外の時刻です", "This time is not cached"),
    ("curl を起動できません。curl を PATH に追加してください", "Could not start curl. Add curl to PATH."),
    ("キャッシュに必要な範囲がありません ({})", "The requested data is not cached ({})"),
    ("まだ履歴がありません", "No command history yet"),
    ("一致する候補がありません", "No matching completions"),
    ("候補の範囲外", "Completion out of range"),
    ("改行や制御文字を含めず、1行ずつ貼り付けてください", "Paste one line at a time without control characters"),
    ("履歴を読めません {}", "Cannot read command history from {}"),
    ("不正な履歴です", "Invalid command history"),
    ("履歴を保存できません {}", "Cannot save command history to {}"),
    ("一致する項目がありません", "No matching items"),
    ("入力欄がありません", "No input field available"),
    ("この図では使用できない操作です", "This action is unavailable for this plot"),
    ("この操作に必要な値を指定してください", "Enter the required values"),
    ("表示できる変数がありません", "No variables to display"),
    ("水平風を選んでください", "Select horizontal wind components"),
    ("描画が停止しました", "Rendering stopped"),
    ("元の地図がありません", "No previous map to restore"),
    ("開始番号は0または1です", "Indices must start at 0 or 1"),
    ("番号は #{} 〜 #{} の範囲で指定してください", "Use an index from #{} to #{}"),
    ("経緯度がありません", "Enter a longitude or latitude"),
    ("方位と軸が一致しません。符号と方位は同時に指定できません", "Use E/W for longitude or N/S for latitude. Omit the sign when using a direction."),
    ("経緯度には数値を指定してください", "Enter a numeric longitude or latitude"),
    ("{} は −{}〜{}° の範囲で指定してください", "{} must be between −{}° and {}°"),
    ("高さまたは気圧の値を指定してください", "Enter a height or pressure"),
    ("高度座標に有限値を指定してください", "Enter a finite level"),
    ("この鉛直軸の単位は {} です", "This vertical axis uses {}"),
    ("{} 軸がありません", "No {} axis is available"),
    ("その時刻はありません。候補　{}", "Time unavailable. Try {}"),
    ("指定した {} の値はありません。候補　{} {}", "Requested {} value unavailable. Try {} {}"),
    ("経度は東向きに0°より広く、360°以内で指定してください", "Specify a longitude span greater than 0° and at most 360° eastward"),
    ("緯度は −90〜90° の範囲で南から北へ幅を持たせて指定してください", "Enter two distinct latitudes from south to north, between −90° and 90°"),
    ("指定した範囲に格子点がありません", "No grid points in this range"),
    ("平均の終了時刻は開始時刻以降を指定してください", "The averaging period must end at or after its start"),
    ("時刻または高度を指定してください", "Select a time or level"),
    ("{} の移動範囲を超えています", "Cannot move beyond the {} range"),
    ("{} は固定中です。「断面」で固定値または平均範囲を変更してください", "{} is fixed. Change its value or averaging range in Sections."),
    ("{} は表示軸です。両端または all を指定してください", "{} is a displayed axis. Specify a range or all."),
    ("{} は表示軸ではありません", "{} is not a displayed axis."),
    ("両端を指定してください。例　{}", "Enter both endpoints, e.g. {}"),
    ("{} は区間平均中です。「断面」で区間を変更するか単一値に切り替えてください", "{} is averaged. Change the range or choose a single value in Sections."),
    ("値または番号が必要です。例　{}", "Enter a value or index, e.g. {}"),
    ("world は引数なしで実行してください", "Use world without arguments"),
    ("この操作は使えません。空欄で Enter を押すと操作一覧、help で使い方を開きます", "Unknown command. Press Enter on an empty line for the menu, or type help."),
    ("異なる2軸を指定してください", "Select two different axes"),
    ("異なる2点を指定してください", "Select two different endpoints"),
    ("両端を .. で区切って指定してください", "Separate the two bounds with .."),
    ("指定した点は表示範囲外です。world で全範囲に戻せます", "Point outside the view. Type world to reset zoom."),
    ("不明な軸です。{}", "Unknown axis {}"),
    ("{} を重複して指定しています", "{} was specified twice"),
    ("{} の固定値または平均範囲を指定してください", "Choose a fixed value or averaging range for {}"),
    ("コマ数には整数を指定してください", "Enter a whole number of frames"),
    ("開始位置から指定できるのは1〜{}コマです", "Frame count must be between 1 and {} from this starting point"),
    ("再生の長さは +4（4コマ）、+1d、+6h、+30min のように指定してください", "Enter a duration such as +4 (4 frames), +1d, +6h or +30min"),
    ("再生の長さが不正です", "Invalid playback duration"),
    ("再生の長さを正の値にしてください", "Playback duration must be positive"),
    ("再生には少なくとも2時刻が必要です", "Playback requires at least two time steps"),
    ("再生範囲が移動可能な区間を超えています", "The playback interval exceeds the available time range"),
    ("再生できる時刻がありません", "No time range to play"),
    ("終了時刻は開始時刻以降を指定してください", "End time must be at or after the start time"),
    ("再生速度は 5 fps または 0.2 s のように指定してください", "Enter a playback speed such as 5 fps or 0.2 s"),
    ("再生速度を正の有限な値で指定してください", "Playback speed must be positive and finite"),

    // 設定と配色
    ("保存場所がありません", "No save location"),
    ("HOME または XDG_CONFIG_HOME を指定してください", "Set HOME or XDG_CONFIG_HOME"),
    ("index_base は 0 または 1 を指定してください", "Set index_base to 0 or 1"),
    ("save_theme は light または dark を指定してください", "Set save_theme to light or dark"),
    ("基準期間が逆です", "The reference period ends before it starts"),
    ("dpi と幅は正の値を指定してください", "DPI and width must be positive"),
    ("movie は h264, h265, gif から選んでください", "Set movie to h264, h265 or gif"),
    ("動画の寸法に正の値を指定してください", "Video dimensions must be positive"),
    ("再生速度は正の値を指定してください", "Playback speed must be positive"),
    ("不明な配色 {}", "Unknown colormap {}"),
    ("色の範囲は下限 < 上限、間隔は正の数で指定してください", "The color scale needs a minimum below the maximum and a positive interval"),
    ("階級数が多すぎます。間隔を広げてください", "Too many color levels. Increase the interval."),
    ("色の間隔が小さすぎます", "The color interval is too small"),
    ("配色が見つかりません。指定名 {}", "Unknown colormap {}"),
    ("色の範囲が不正です。下限 {}、上限 {}", "Invalid color range from {} to {}"),
    ("対称な色範囲を設定できません", "Cannot set a symmetric color range"),

    // ファイルおよび登録データの読み込み
    ("vl PATH...、vl -d [[VAR,...] DATASET] または vl -g era5 [VAR,...] [PERIOD]", "vl PATH..., vl -d [[VAR,...] DATASET] or vl -g era5 [VAR,...] [PERIOD]"),
    ("不明なオプション {}。パスの先頭が - のときは -- を付けてください。vl PATH...、vl -d [[VAR,...] DATASET] または vl -g era5 [VAR,...] [PERIOD]", "Unknown option {}. Use -- before paths starting with a hyphen. Try vl PATH..., vl -d [[VAR,...] DATASET] or vl -g era5 [VAR,...] [PERIOD]"),
    ("変数指定を確認してください。{}", "Check the variable selection {}"),
    ("閉じていない波括弧です。{}", "Unclosed brace in {}"),
    ("波括弧の入れ子は指定できません。{}", "Nested braces are unsupported in {}"),
    ("波括弧には候補を列挙してください。{}", "List alternatives inside the braces in {}"),
    ("波括弧の組み合わせが多すぎます。{}", "Too many brace expansions in {}"),
    ("対応する開き括弧がありません。{}", "Unmatched closing brace in {}"),
    ("通常ファイルではありません。{}", "Expected a regular file at {}"),
    ("パターンを解釈できません。{}", "Invalid file pattern {}"),
    ("該当ファイルなし。{}", "No files match {}"),
    ("{} の {} と時刻座標が一致しません。{} 〜 {}", "{} specifies {} but the time coordinates span {} to {}"),
    ("描画できる物理量がありません。", "No plottable variables"),
    ("変数 {} がありません。ほかの候補 {}", "Variable {} is missing. Available variables include {}"),
    ("読み取れるデータがありません。", "No readable data"),
    ("HOME が未設定です。", "Set HOME"),
    ("HOME または XDG_CONFIG_HOME を指定してください。", "Set HOME or XDG_CONFIG_HOME"),
    ("設定を読めません。{}", "Cannot read settings from {}"),
    ("設定の書式を確認してください。{}", "Check the settings format in {}"),
    ("ホスト名を取得できません。{}", "Cannot determine the host name. {}"),
    ("ホスト名が長すぎます。", "Host name too long"),
    ("{} の datasets.{}", "{} [datasets.{}]"),
    ("データセットが未登録です。{} に登録してください。", "No datasets registered. Add a dataset to {}."),
    ("データセットを選択してください", "Select a dataset"),
    ("未登録のデータセットです。{}", "Unknown dataset {}"),
    ("{} の [{}] に {} がありません。", "{} is missing an entry in [{}] for {}"),
    ("[hosts.{}] に {} がありません。", "[hosts.{}] has no entry for {}"),
    ("保存場所は絶対パスか ~/ から指定してください。{}", "Use an absolute path or a path starting with ~/ for {}"),
    ("pattern は root からの相対パスを指定してください。", "Set pattern to a path relative to root"),
    ("変数 {} の対応先が空です。", "Empty mapping for variable {}"),
    ("変数 {} には異なる補足属性が指定されています。", "Conflicting metadata overrides for variable {}"),
    ("{} には期間を指定できる時刻軸がありません。", "{} has no time axis for selecting a period"),
    ("{} の指定期間 {} 〜 {} に対応するデータがありません。収録期間 {} 〜 {}", "{} has no data from {} to {}. Available dates run from {} to {}."),
    ("気候値の参照元を確認してください。{}", "Check the climatology source {}"),
    ("{} の参照先が重複しています。{}, {}", "{} has duplicate reference sources in {} and {}"),
    ("{} 内に {} と一致する参照系列が {} 件あります。{}", "{} needs one reference series matching {}. Found {}. {}"),
    ("重ねる変数を選んでください。", "Select variables to overlay"),
    ("{} と {} の水平格子が異なります。", "{} and {} have different horizontal grids"),
    ("{} と {} の水平格子に補間できる共通領域がありません。", "No horizontal grid points are available for interpolation between {} and {}."),
    ("{} と {} は暦または時刻軸の有無が異なります。", "{} and {} differ in calendar or in whether they have a time axis"),
    ("共通する時刻がありません。", "No times in common"),
    ("{} と {} の鉛直軸の種類が異なります。", "{} and {} have different vertical coordinate types"),
    ("共通する層がありません。", "No levels in common"),
    ("変数の番号が範囲外です。", "Variable index out of range"),
    ("時刻の範囲外です。", "Time out of range"),
    ("層の範囲外です。", "Level out of range"),
    ("{} の時刻・層または区間が競合します。{} と {} から選択してください。", "{} has conflicting times, levels or intervals. Choose between {} and {}."),
    ("時刻・層の範囲外です。t={}, z={}", "Time or level out of range (t={}, z={})"),

    // GrADS の記述ファイルとバイナリ
    ("OPTIONS に値がありません", "OPTIONS requires a value"),
    ("バイト順の指定が矛盾しています", "Conflicting byte order settings"),
    ("未対応の OPTIONS です。{}", "Unsupported OPTIONS value {}"),
    ("{} の文字列長が不正です", "Invalid string length for {}"),
    ("{} の文字列座標を読めません", "Cannot read string coordinates for {}"),
    ("{} の文字列座標が欠測です", "Missing string coordinates for {}"),
    ("{} の文字列座標が空です", "Empty string coordinates for {}"),
    ("座標値が不正です", "Invalid coordinate value"),
    ("格子点数には正の整数が必要です", "The grid point count must be a positive integer"),
    ("格子間隔が0です", "Grid spacing cannot be zero"),
    ("LEVELS の座標が不足しています", "Too few coordinates in LEVELS"),
    ("LEVELS の座標が多すぎます", "Too many coordinates in LEVELS"),
    ("空間軸には LINEAR または LEVELS を指定してください", "Use LINEAR or LEVELS for spatial axes"),
    ("ctl の lev 属性 positive と units を確認してください","Check positive and units for lev in the ctl file"),
    ("変数の層数が ZDEF を超えています", "The variable has more levels than ZDEF defines"),
    ("標準の32 bit 浮動小数点配列だけに対応しています", "Only standard 32-bit floating-point arrays are supported"),
    ("項目が重複しています", "Duplicate directive"),
    ("DSET が空です", "DSET is empty"),
    ("VARS の変数数には正の整数が必要です", "VARS requires a positive integer variable count"),
    ("変数の記述が不足しています", "Too few variable definitions"),
    ("ENDVARS が必要です。{}", "Expected ENDVARS at {}"),
    ("GrADS バイナリでは未対応の指定です。{}", "Unsupported GrADS binary directive {}"),
    ("{} 変数名が重複しています", "{} has a duplicate variable name"),
    ("TDEF の開始日時が不正です", "Invalid TDEF start date or time"),
    ("TDEF の月名が不正です", "Invalid month name in TDEF"),
    ("TDEF は LINEAR を指定してください", "Use LINEAR for TDEF"),
    ("TDEF の間隔が不正です", "Invalid TDEF interval"),
    ("TDEF の個数と間隔には正の整数が必要です", "The TDEF count and interval must be positive integers"),
    ("TDEF の単位は mn, hr, dy, mo, yr のいずれかです", "Use mn, hr, dy, mo or yr for the TDEF interval"),
    ("未対応の DSET テンプレートです。%{}", "Unsupported DSET template %{}"),
    ("同じ DSET が離れた時刻に現れます。{}", "Nonconsecutive time steps refer to the same DSET file {}"),
    ("FILEHEADER がファイル長を超えています", "FILEHEADER exceeds the file size"),
    ("ファイル長が不正です。ヘッダー {} B、データ {} B × {} 面、実ファイル {} B", "File size mismatch. Header {} B, data {} B × {} planes, actual size {} B."),
    ("4バイトのレコード長に収まりません", "Record length exceeds the 4-byte limit"),
    ("SEQUENTIAL のレコード長が不正です。位置 {} B、期待値 {} B", "Invalid SEQUENTIAL record length at byte {}. Expected {} B."),
    ("水平面が大きすぎます", "Horizontal grid too large"),
    ("レコード数が多すぎます", "Too many records"),
    ("層が範囲外です", "Level out of range"),
    ("時刻が範囲外です", "Time out of range"),

    // GRIB
    ("ecCodes を読み込めません。VILOKA_ECCODES_LIB でライブラリを指定できます。{}", "Cannot load ecCodes. Set VILOKA_ECCODES_LIB to the library path. {}"),
    ("GRIB メッセージがありません", "No GRIB messages found"),
    ("GRIB {} は未対応です。経度・緯度がそれぞれ1次元の直交格子が必要です", "Unsupported GRIB grid {}. Use a rectilinear grid with 1D longitude and latitude coordinates."),
    ("GRIB scanningMode={} は未対応です", "Unsupported GRIB scanningMode={}"),
    ("GRIB {} の期間が一致しません", "Conflicting time intervals for GRIB {}"),
    ("GRIB {} の同一面が重複しています。@ {} / @ {}", "Duplicate GRIB field for {} at byte offsets {} and {}"),

    // 作図と統計
    ("断面・気候値の処理が必要です", "This view requires section or climatology processing"),
    ("変数が選択されていません", "Select a variable"),
    ("時刻または層が範囲外です", "Time or level out of range"),
    ("時刻または層が範囲外です。t={}, z={}", "Time or level out of range (t={}, z={})"),
    ("変数が見つかりません", "Variable not found"),
    ("重ねる変数の格子・軸が一致しません", "The selected variables have different grids or axes"),
    ("対応する水平風の組を選んでください", "Select a matching pair of horizontal wind components"),
    ("異なる2軸を選んでください", "Select two different axes"),
    ("{} の指定が範囲外です", "{} selection out of range"),
    ("入力が変更されたため統計を保存できません。開き直してください。{}", "Input changed. Reopen the data to save statistics for {}"),
    ("統計はメモリ内だけに保持します。{} を使用できません。{}", "Keeping statistics in memory only. Cannot use {}. {}"),
    ("別の端末で統計が再構築されました。データを開き直してください。", "Another session rebuilt the statistics. Reopen the data."),
    ("格子と読み取った値の数が一致しません", "The number of values differs from the grid size"),

    // 解析
    ("解析方法を指定してください", "Select a calculation"),
    ("解析方法を確認してください", "Check the selected calculation"),
    ("軸は lon、lat、lev、time から選んでください", "Choose lon, lat, lev or time"),
    ("軸と範囲を指定してください", "Specify an axis and a range"),
    ("平均範囲の両端を指定してください", "Enter both ends of the averaging range"),
    ("時系列の時間軸は固定できません", "A time series requires a varying time axis"),
    ("集計後の図にはほかに2つの軸が必要です", "Two other axes must remain available for the plot"),
    ("積分する軸と範囲を指定してください", "Specify an axis and integration bounds"),
    ("積分する軸と変数を確認してください", "Check the integration axis and variable"),
    ("積分範囲を 開始..終了 で指定してください", "Enter the integration bounds as start..end"),
    ("積分範囲の両端に異なる値を指定してください", "Enter distinct integration bounds"),
    ("積分範囲がデータの外です", "Integration bounds are outside the data range"),
    ("積分範囲がデータの外にあるか、格子境界に隙間または重複があります", "The integration range extends beyond the data or includes gaps or overlapping cells"),
    ("積分する軸に十分な格子点がありません", "Too few grid points along the integration axis"),
    ("積分軸の座標と境界の長さが一致しません", "The coordinates and bounds of the integration axis differ in length"),
    ("経度の積分範囲は1周以内で指定してください", "The longitude range for integration cannot exceed 360°"),
    ("鉛直積分には気圧または長さの単位が必要です", "Vertical integration requires pressure or length units"),
    ("積算値の時間積分には時間境界が必要です", "Time integration of accumulated values requires time bounds"),
    ("区間平均値の時間積分には平均期間が必要です", "Time integration of interval means requires an averaging period"),
    ("風向の積分・微分には風の成分を選んでください", "Select a wind component instead of a direction for integration or differentiation"),
    ("積算値の時間積分は積算区間の境界を指定してください", "Use the boundaries of the accumulation intervals as integration limits"),
    ("微分する軸には2点以上必要です", "Differentiation requires at least two points along the selected axis"),
    ("鉛直勾配には気圧または長さの単位が必要です", "Vertical gradients require pressure or length units"),
    ("水平方向の微分を指定してください", "Select a horizontal derivative"),
    ("水平勾配には経度・緯度とも2点以上必要です", "Horizontal gradients require at least two longitudes and two latitudes"),
    ("経度方向の微分には2点以上必要です", "Zonal derivatives require at least two longitudes"),
    ("周期経度の微分には3点以上必要です", "A periodic longitude axis requires at least three points for differentiation"),
    ("緯度方向の微分には2点以上必要です", "Meridional derivatives require at least two latitudes"),
    ("風の演算を選んでください", "Select a wind calculation"),
    ("東西風と南北風の変数名を指定してください", "Specify the zonal and meridional wind variable names"),
    ("対応する東西風と南北風を選んでください", "Select matching zonal and meridional wind components"),
    ("現在の図と風の格子・軸が一致しません", "The wind and current plot have different grids or axes"),
    ("東西風が見つかりません", "Zonal wind not found"),
    ("南北風が見つかりません", "Meridional wind not found"),
    ("南北風が必要です", "The meridional wind component is required"),
    ("変数が見つかりません。{}", "Variable not found. Check the name {}"),
    ("同名の変数が複数あります。一覧から選んでください", "Several variables share this name. Select one from the list."),
    ("平均は mean、合計は sum を指定してください", "Use mean or sum for resampling"),
    ("間隔には正の整数と単位を指定してください。例 6h、1d、1mo", "Enter a positive integer and unit, e.g. 6h, 1d or 1mo"),
    ("元データの間隔以上のリサンプリング間隔を指定してください", "Use an interval at least as long as the original time step"),
    ("対象期間に時刻がありません", "No samples fall in this period"),
    ("時刻軸がありません", "No time axis"),
    ("風向は合計できません。平均を選んでください", "Wind direction cannot be summed. Choose mean."),
    ("入力の時間区間を分割しない間隔を指定してください", "Choose an interval that does not split the original time cells"),
    ("集計後の時刻数が多すぎます。間隔を広げてください", "Too many resampled times. Choose a longer interval."),
    ("水平面の格子が一致しません", "The horizontal grids do not match"),
    ("緯度行が不足しています", "Not enough latitude rows"),

    // 断面、平均、気候値
    ("{} の範囲を確認してください", "Check the {} range"),
    ("{} のセル境界が不正です", "{} has invalid cell bounds"),
    ("{} の時間区間が不正です", "{} has invalid time intervals"),
    ("{} の代表時間が不明です。時間境界を指定してください", "{} has no clear sample durations. Specify time bounds."),
    ("水平面の形状・変数が一致しません", "The horizontal grid shapes or variables differ"),
    ("気候値または偏差を選択してください", "Select climatology or anomaly"),
    ("平滑化する日付が範囲外です", "Date outside the smoothing range"),
    ("気候値には時刻軸が必要です", "Climatology requires a time axis"),
    ("計算済み気候値の基準期間と有効年数を確認してください", "Check the reference period and valid year count of the precomputed climatology"),
    ("年平均値から月別・日別の気候値は計算できません", "Annual means cannot provide a monthly or daily climatology"),
    ("気候値の対象時間が一致しません。平均・積算する時間区間をそろえてください", "Climatology requires matching averaging or accumulation intervals."),
    ("水平風の暦と格子を確認してください", "Check the calendars and grids of the wind components"),
    ("同じ年の標本が重複しています。時刻間隔を確認してください", "Duplicate samples within a year. Check the time interval."),
    ("収録期間は{}〜{}年です。基準期間を変更してください", "Data cover {} to {}. Change the reference period."),
    ("基準期間が長すぎます", "Reference period too long"),
    ("平滑化は日別データでのみ使用できます", "Smoothing requires daily data"),
    ("平滑化には基準期間内の通年の日別データが必要です", "Smoothing requires daily data covering the full annual cycle within the reference period"),
    ("{} に {} の実値がありません", "{} has no value at {}"),

    // 投影、表示、保存
    ("未対応の図法です: {}", "Unsupported projection {}"),
    ("経緯度の指定範囲を確認してください", "Check the longitude and latitude ranges"),
    ("描画領域がありません", "No plot area available"),
    ("投影中心の経緯度を確認してください", "Check the projection center coordinates"),
    ("標準緯線を確認してください", "Check the standard parallels"),
    ("この図法に指定範囲が含まれません", "The requested region is outside this projection"),
    ("この図法では指定範囲を表示できません", "This projection cannot show the requested region"),
    ("対数軸には正の値が必要です", "Logarithmic axes require positive values"),
    ("時間区間が重なるため pcolormesh にできません。contourf または contour を選んでください", "Time intervals overlap. Choose contourf or contour instead of pcolormesh."),
    ("空の座標軸です", "Empty coordinate axis"),
    ("描画寸法が不正です", "Invalid plot dimensions"),
    ("描画領域が小さすぎます", "Plot area too small"),
    ("画面の寸法と画素数が一致しません", "Window dimensions do not match the pixel count"),
    ("描画ウィンドウを更新できません。{}", "Cannot update the plot window. {}"),
    ("同じ名前のファイルがあります。{}", "File already exists at {}"),
    ("保存先を確認してください", "Check the save location"),
    ("保存先を確認してください。{}", "Check the output directory {}"),
    ("保存ファイル名を確認してください", "Check the output file name"),
    ("拡張子は .{} を指定してください", "Use the .{} file extension"),
    ("描画が終わるまでお待ちください", "Wait for the plot to finish rendering"),
    ("表示する図がありません", "No plot to display"),
    ("図の幅を確認してください", "Check the figure width"),
    ("動画を保存するには時間軸が必要です", "Saving an animation requires a time axis"),
    ("GIF の表示時間は1コマあたり0.01〜655.35秒で指定してください", "GIF frame duration must be between 0.01 and 655.35 seconds"),
    ("動画形式を選んでください", "Choose an animation format"),
    ("FFmpeg を起動できません。PATH または VILOKA_FFMPEG を確認してください", "Cannot start FFmpeg. Check PATH or VILOKA_FFMPEG."),
    ("FFmpeg で {} を利用できません", "FFmpeg cannot use the {} encoder"),
    ("動画の長辺を確認してください", "Check the longer video dimension"),
    ("FFmpeg を起動できません", "Cannot start FFmpeg"),
    ("動画を保存できません", "Cannot save the animation"),
    ("保存を中止しました", "Save canceled"),

    // 読み込み中の通知と接続
    ("ERA5 の通信を一時停止しています。{} 秒後に再度お試しください", "ERA5 requests paused. Try again in {} seconds"),
    ("対話操作には端末が必要です", "Interactive mode requires a terminal"),
    ("起動情報がありません", "Missing startup information"),
    ("中止しました", "Canceled"),
    ("読み取りが異常終了しました", "Data reader stopped unexpectedly"),
    ("履歴ファイルを指定できません", "Cannot determine the history file path"),
    ("送信する面が大きすぎます", "The requested slice is too large to send"),
    ("接続が閉じました", "Connection closed"),
    ("切断中です", "Disconnected"),
    ("相手側の Viloka の版、またはログイン時の標準出力を確認してください", "Check the remote Viloka version and any output printed at login"),
    ("通信データの長さが不正です", "Invalid message length"),
    ("展開サイズが一致しません", "Unexpected decompressed size"),
    ("接続先を指定するときは手元から Viloka を起動してください", "Start Viloka locally when specifying a remote host"),
    ("同じ接続先のパスを指定してください", "Use paths on the same remote host"),

    // 座標、netCDF、CF 属性
    ("経度・緯度がありません", "Missing longitude or latitude"),
    ("緯度の範囲が不正です", "Invalid latitude range"),
    ("格子座標が欠測です", "Missing grid coordinates"),
    ("経度座標 {} が重複しています", "Duplicate longitude {}"),
    ("{} の座標が重複しています", "Duplicate coordinates for {}"),
    ("セル面積の形状が不正です", "Invalid cell area dimensions"),
    ("座標と境界の長さが一致しません", "Coordinates and bounds have different lengths"),
    ("水平面と軸の大きさが一致しません", "Horizontal field dimensions do not match the axes"),
    ("同じ経度を表す2列の値が一致しません", "Two columns at the same longitude have different values"),
    ("{} の {} はスカラーで指定してください", "{} requires a scalar {} attribute"),
    ("{} の valid_range は2値必要です", "{} requires two values for valid_range"),
    ("{} の有効範囲またはスケールが不正です", "{} has an invalid range or scale"),
    ("{} の鉛直方向が不明です。positive 属性に up / down を設定してください", "{} has no vertical direction. Set positive to up or down."),
    ("{} の気圧座標と positive 属性が矛盾しています", "{} has a pressure coordinate inconsistent with its positive attribute"),
    ("{} の座標・境界・面積に欠測があります", "{} has missing coordinates, bounds or areas"),
    ("{} の境界 {} がありません", "{} is missing bounds {}"),
    ("{} の境界は各座標につき2値で指定してください", "{} requires two bounds per coordinate"),
    ("netCDF-C を読み込めません。VILOKA_NETCDF_LIB でライブラリを指定できます。{}", "Cannot load netCDF-C. Set VILOKA_NETCDF_LIB to the library path. {}"),
    ("{} は通常のファイルではありません", "{} is not a regular file"),
    ("netCDF の読み取りが中断されました", "Reading netCDF data was interrupted"),
    ("{} が更新されました。開き直してください", "{} has changed. Reopen the file."),
    ("次元数が一致しません", "Dimension count mismatch"),
    ("{} の次元数が変わりました", "{} has a different number of dimensions"),
    ("{} の位置が範囲外です", "{} position out of range"),
    ("配列が大きすぎます", "Array too large"),
    ("{} に対応する軸がありません", "No matching axis for {}"),
    ("{} は{}次元の座標です。1次元の経度・緯度、時刻、鉛直座標を指定してください", "{} is a {}D coordinate. Use 1D longitude, latitude, time and vertical coordinates."),
    ("座標が複数あります。{} と {}", "Ambiguous coordinates {} and {}"),
    ("{} の地理座標を coordinates 属性で指定してください", "Specify the geographic coordinates of {} in its coordinates attribute"),
    ("格子定義 {} がありません", "Missing grid mapping {}"),
    ("{} の格子 {} は未対応です。緯度・経度がそれぞれ1次元の格子を指定してください", "{} uses an unsupported grid ({}). Use 1D latitude and longitude coordinates."),
    ("{} に長さが0または不正な時間区間があります", "{} has an empty or invalid time interval"),
    ("格子の面積 {} がありません", "Missing cell area variable {}"),
    ("{} の格子が異なります", "{} uses a different grid"),
    ("{} に正でない面積があります", "{} has nonpositive cell areas"),
    ("経度軸がありません", "Missing longitude axis"),
    ("緯度軸がありません", "Missing latitude axis"),
    ("独立した緯度・経度・時刻・鉛直の軸が必要です", "Latitude, longitude, time and vertical axes must be independent"),
    ("次元 {} が空です", "Dimension {} is empty"),
    ("緯度・経度がそれぞれ1次元の物理量がありません。変数 {}", "No variables with 1D latitude and longitude. Variables checked include {}"),

    // 暦と時刻
    ("未対応の暦です。calendar={}", "Unsupported calendar={}"),
    ("{} 暦にこの日付はありません。{}", "{} calendar has no date {}"),
    ("時刻の範囲外です。{}", "Time out of range ({})"),
    ("時刻は秒単位で指定してください。", "Specify time in whole seconds"),
    ("日時の計算範囲を超えました", "Date or time exceeds the supported range"),
    ("年が範囲外です", "Year out of range"),
    ("日時は 2025-01-01 10:00Z のように指定してください。入力 {}", "Use a date and time like 2025-01-01 10:00Z. Received {}"),
    ("年から順に指定してください。例 2025/1/1 10:00Z", "Enter the year first, e.g. 2025/1/1 10:00Z"),
    ("時差が範囲外です。{}", "UTC offset out of range ({})"),
    ("この暦では時間単位を解釈できません。{} ({})", "Unsupported time units {} for calendar {}"),
    ("時間単位に基準日時がありません", "Time units lack a reference date"),
    ("時間座標の単位を解釈できません。{}", "Unrecognized time units {}"),
    ("グレゴリオ暦への改暦以前の基準日・時刻は未対応です。{}", "Reference dates before the Gregorian reform are unsupported. Received {}"),
    ("時間座標を整数秒として表せません。{} {}", "Time coordinate cannot be represented in whole seconds ({} {})"),

    // 数式の構文、座標照合、評価
    ("微分する式に対象の軸がありません","The expression does not vary along the differentiation axis"),
    ("積分する式に対象の軸がありません","The expression does not contain the integration axis"),
    ("設定した期間に共通する時刻がありません","No times in common in the configured period"),
    ("= は左辺名の後に一度だけ指定してください", "Use = once, after the result name"),
    ("= の左に結果名を指定してください", "Enter a result name before ="),
    ("where の後は a=2, b=.5 のように指定してください", "Use where a=2, b=.5 to specify coefficients"),
    ("係数名が不正です", "Invalid coefficient name"),
    ("係数 {} は変数、定数または関数と重複しています", "Coefficient {} conflicts with a variable, constant or function"),
    ("係数には有限の数値を指定してください", "Coefficients must be finite numbers"),
    ("係数 {} が重複しています", "Duplicate coefficient {}"),
    ("有限の数値を指定してください", "Enter a finite number"),
    ("引用変数を ` で閉じてください", "Close the quoted variable name with `"),
    ("変数番号は @1 のように指定してください", "Use a variable index such as @1"),
    ("未対応の文字 {}", "Unsupported character {}"),
    ("式の項数または深さが上限を超えています", "The expression exceeds the term or depth limit"),
    ("{} は同名の変数が複数あります。@番号で指定してください", "{} matches multiple variables. Use an @ index."),
    ("変数 {} が見つかりません", "Variable {} not found"),
    ("定数 {} が見つかりません", "Constant {} not found"),
    ("未知の名前です。積は * で区切ってください", "Unknown name. Separate factors with *."),
    ("{} の積の解釈が複数あります。* で区切ってください", "Ambiguous product {}. Separate factors with *."),
    ("軸は x, y, t, lev, p, z から指定してください", "Choose an axis from x, y, t, lev, p or z"),
    ("積分の端点は数値、日時、軸の端点名で指定してください", "Use a number, date/time or axis endpoint name for each integration bound"),
    ("式の深さが上限を超えています", "The expression exceeds the depth limit"),
    ("変数番号が範囲外です", "Variable index out of range"),
    ("数値、変数または ( が必要です", "Expected a number, variable or ("),
    ("式は {} byte 以内で指定してください", "The expression must be at most {} bytes"),
    ("括弧の深さが上限を超えています", "The parentheses exceed the depth limit"),
    ("正規化した式が長すぎます", "The normalized expression is too long"),
    ("式の後に余分な入力があります", "Unexpected input after the expression"),
    ("数式は1行で入力してください", "Enter the expression on one line"),
    ("数式には少なくとも1つの変数が必要です", "The expression must contain at least one variable"),
    ("未取得の変数があります", "Some variables have not been loaded"),
    ("数式の変数番号が範囲外です", "An expression variable index is out of range"),
    ("数式の参照元が一致しません", "The expression's source variables do not match"),
    ("数式の表示対象がありません", "The expression display field is missing"),
    ("数式の参照元がありません", "Expression source is missing"),
    ("変数の読み取りを再開できません", "Cannot resume reading the variable"),
    ("変数 {} を一意に特定できません", "Cannot uniquely identify variable {}"),
    ("読込後に変数名の解釈が変わりました。* で積を明示してください", "Variable names were interpreted differently after loading. Separate factors with *."),
    ("数式または移流の計算は実行されていません", "No expression or advection calculation has been run"),
    ("指定期間に共通する時刻がありません", "No times are shared in the requested period"),
    ("数式の参照元がありません。", "Expression source is missing"),
    ("数式の変数を指定してください。", "Specify variables for the expression"),
    ("{} の座標と境界の形状が不正です。", "Invalid coordinate or bounds dimensions for {}"),
    ("{} の時刻または層が重複しています。", "{} has duplicate times or levels"),
    ("{} と {} のセル面積が異なります。", "{} and {} have different cell areas"),
    ("{} と {} の系列・予報条件が異なります。", "{} and {} have different series or forecast settings"),
    ("{} と {} の暦が異なります。", "{} and {} use different calendars"),
    ("{} と {} の時間集計方法が異なります。", "{} and {} use different time aggregation methods"),
    ("{} と {} の鉛直軸の単位または方向が異なります。", "{} and {} have different vertical units or directions"),
    ("{} と {} の鉛直座標の基準が異なります。", "{} and {} use different vertical references"),
    ("{} の時間区間が他の参照元と異なります。", "{} has different time intervals from the other sources"),
    ("{} の層境界が他の参照元と異なります。", "{} has different level bounds from the other sources"),
    ("鉛直軸には気圧または長さの単位が必要です", "The vertical axis must use pressure or length units"),
    ("積分端点と鉛直軸の単位が異なります", "The integration bounds and vertical axis use different units"),
    ("水平格子がありません", "The horizontal grid is missing"),
    ("定数がありません", "Constant is missing"),
    ("変数がありません", "Variable is missing"),
    ("dp には気圧軸が必要です", "dp requires a pressure axis"),
    ("dz には高度軸が必要です", "dz requires a height axis"),

    // LaTeX では入力したコマンド、識別子、端点をそのまま残す。
    ("数式が長すぎます", "The expression is too long"),
    ("\\left の後には (, [ または | が必要です", "Expected (, [ or | after \\left"),
    ("\\right に対応する \\left がありません", "No matching \\left for \\right"),
    ("\\left に対応する \\right がありません", "No matching \\right for \\left"),
    ("数式の入れ子が深すぎます", "The expression is nested too deeply"),
    ("LaTeX コマンドが必要です", "Expected a LaTeX command"),
    ("途中で終わった LaTeX コマンドです", "Incomplete LaTeX command"),
    ("'{}' が必要です", "Expected '{}'"),
    ("'{}' がありません", "Missing '{}'"),
    ("添字には識別子または数値を指定してください", "Use an identifier or number as the subscript"),
    ("未対応の LaTeX コマンドです", "Unsupported LaTeX command"),
    ("数式の引数が必要です", "Expected an expression argument"),
    ("べきには数値、識別子または {...} を指定してください", "Use a number, identifier or {...} for the exponent"),
    ("識別子を指定してください", "Enter an identifier"),
    ("未対応の LaTeX コマンド \\{}", "Unsupported LaTeX command \\{}"),
    ("未対応の微分・積分座標 {}", "Unsupported differentiation or integration coordinate {}"),
    ("偏微分には /∂x の形が必要です", "Use /∂x for a partial derivative"),
    ("偏微分の分母には ∂x が必要です", "Use ∂x in the denominator of a partial derivative"),
    ("未対応の偏微分座標 {}", "Unsupported partial differentiation coordinate {}"),
    ("偏微分の対象が必要です", "Specify the expression to differentiate"),
    ("分数の分子と分母が必要です", "A fraction needs both a numerator and a denominator"),
    ("偏微分は \\frac{\\partial q}{\\partial x} の形で指定してください", "Use \\frac{\\partial q}{\\partial x} for a partial derivative"),
    ("積分の端点には有限の数値が必要です", "LaTeX integration bounds must be finite numbers"),
    ("積分の下端が必要です", "The lower integration bound is required"),
    ("積分の上端が必要です", "The upper integration bound is required"),
    ("入れ子の積分には integral を使ってください", "Use integral for nested integrals"),
    ("積分の対象が必要です", "Specify the expression to integrate"),
    ("積分の微分記号がありません", "The integral is missing a differential"),
    ("積分には \\,dp や \\,dz のような微分記号が必要です", "An integral needs a differential such as \\,dp or \\,dz"),
    ("数式の項が多すぎます", "The expression has too many terms"),
    ("対数の底には 10 または e を指定してください", "Use 10 or e as the logarithm base"),
    ("引用識別子が閉じていません", "The quoted identifier is not closed"),

    // データセットの選択と期間
    ("pattern と patterns は root からの相対パスを指定してください。", "Use paths relative to root for pattern and patterns"),
    ("{} の指定期間 {} 〜 {} を確認してください。", "Check the requested period for {} ({} to {})."),

    // 移流の入力と風の選択
    ("風の成分を確認してください。{}", "Check the wind component: {}"),
    ("風の成分を確認してください", "Check the wind components"),
    ("地上と上空の風や変数を組み合わせることはできません", "Cannot combine surface and upper-air winds or variables"),
    ("鉛直移流には2層以上の気圧軸または高度軸が必要です", "Vertical advection requires a pressure or height axis with at least two levels"),
    ("気圧軸には気圧速度 ω（Pa/s）、高度軸には鉛直速度 w（m/s）が必要です", "A pressure axis requires pressure velocity ω (Pa/s); a height axis requires vertical velocity w (m/s)"),
    ("同名の風が複数あります。@番号で選んでください", "Multiple winds have the same name. Select one by @ index."),
    ("風の成分を読み込めませんでした", "Could not load the wind components"),
    ("東西風と南北風の高度が一致しません", "The zonal and meridional winds are at different heights"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_match_once_and_keep_every_argument() {
        let mut seen = std::collections::HashSet::new();
        for &(ja, en) in MESSAGES {
            assert!(seen.insert(ja), "duplicate diagnostic {ja}");
            assert_eq!(ja.matches("{}").count(), en.matches("{}").count(), "{ja}");
            assert_eq!(
                translated(&ja.replace("{}", "X")),
                en.replace("{}", "X"),
                "{ja}"
            );
        }
    }

    #[test]
    fn names_are_data_even_if_they_look_like_diagnostics() {
        for name in [
            "気温、降水",
            "変数 水蒸気",
            "t{} 軸がありません",
            "時刻の範囲外です。",
            "雨量: 時刻の範囲外です。",
        ] {
            let english = translated(&format!("未登録のデータセットです。{name}"));
            assert_eq!(english, format!("Unknown dataset {name}"));
            assert_eq!(translated(&english), english);
        }
        assert_eq!(translated("変数 気温の範囲"), "変数 気温の範囲");
        assert_eq!(translated("plot /data/気温.nc"), "plot /data/気温.nc");
    }

    #[test]
    fn preserves_context_and_multiline_warnings() {
        let message = "読み取れるデータがありません。\n/data/雨.nc: 変数 雨量: 雨量 の次元数が変わりました\nera5*.nc: 変数 t がありません。ほかの候補 u, v";
        assert_eq!(
            translated(message),
            "No readable data\n/data/雨.nc: Variable 雨量: 雨量 has a different number of dimensions\nera5*.nc: Variable t is missing. Available variables include u, v"
        );
        assert_eq!(
            translated("map.toml: 未対応の図法です: 地図: A"),
            "map.toml: Unsupported projection 地図: A"
        );
    }

    #[test]
    fn localized_hints_keep_commands_indices_and_units() {
        assert_eq!(
            translated("両端を指定してください。例　lon 60 150"),
            "Enter both endpoints, e.g. lon 60 150"
        );
        assert_eq!(
            translated("番号は #0 〜 #19 の範囲で指定してください"),
            "Use an index from #0 to #19"
        );
        assert_eq!(
            translated("指定した lev の値はありません。候補　850、700 hPa"),
            "Requested lev value unavailable. Try 850, 700 hPa"
        );
        assert_eq!(
            translated("その時刻はありません。候補　00:00Z、06:00Z"),
            "Time unavailable. Try 00:00Z, 06:00Z"
        );
    }

    #[test]
    fn translates_expression_errors_without_changing_input() {
        use crate::calc::{Names, Symbol};
        let mut names = Names {
            count: 1,
            ..Default::default()
        };
        names.entries.insert("q".into(), Symbol::Field(0));
        let error = names.parse("q + missing").unwrap_err().to_string();
        assert_eq!(translated(&error), "Position 5: missing not found");

        let input = r"\int_{1000}^{500} q\,du";
        let error = names.parse(input).unwrap_err().to_string();
        let english = translated(&error);
        assert!(english.contains(&format!("{input:?}")), "{english}");
        assert!(
            english.contains(r"An integral needs a differential such as \,dp or \,dz"),
            "{english}"
        );
        assert_eq!(translated(&english), english);

        let error = names
            .parse(r"\frac{\partial q}{x}")
            .unwrap_err()
            .to_string();
        let english = translated(&error);
        assert!(
            english.contains(r"Use \frac{\partial q}{\partial x} for a partial derivative"),
            "{english}"
        );
        let error = names.parse(r"q + \unknown").unwrap_err().to_string();
        assert!(
            translated(&error).contains(r"Unsupported LaTeX command \unknown"),
            "{error}"
        );
        let error = names
            .parse(r"\mathrm{q} + `foo: bar`")
            .unwrap_err()
            .to_string();
        let english = translated(&error);
        assert!(english.starts_with("Normalized expression "), "{english}");
        assert!(english.contains("Variable foo: bar not found"), "{english}");
        assert_eq!(translated(&english), english);
    }

    #[test]
    fn translates_coordinate_and_advection_diagnostics() {
        assert_eq!(
            translated("気温 と u の鉛直軸の単位または方向が異なります。"),
            "気温 and u have different vertical units or directions"
        );
        assert_eq!(
            translated("風の成分を確認してください。ω"),
            "Check the wind component: ω"
        );
        assert_eq!(
            translated("計算結果の参照元を確認してください"),
            "Check the source fields for this calculation"
        );
        assert_eq!(
            translated("加減算する量の単位が一致しません（K と Pa）"),
            "The units of the quantities being added or subtracted differ (K and Pa)"
        );
    }

    #[test]
    fn original_ctl_diagnostic_and_english_keep_the_source_line() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("気温: 850hPa.ctl");
        std::fs::write(&path, "DSET ^気温.bin\nOPTIONS 不明\n")?;
        let error = crate::ctl::open(&path).err().expect("invalid OPTIONS");
        let original = format!("{error:#}");
        let location = format!("{}:2 OPTIONS 不明", path.display());
        assert_eq!(original, format!("{location}: 未対応の OPTIONS です。不明"));
        assert_eq!(
            translated(&original),
            format!("{location}: Unsupported OPTIONS value 不明")
        );
        for directive in [
            "DSET", "UNDEF", "XDEF", "YDEF", "ZDEF", "TDEF", "VARS", "ENDVARS",
        ] {
            assert_eq!(
                translated(&format!("{directive} がありません")),
                format!("Missing {directive}")
            );
        }
        assert_eq!(translated("気温 がありません"), "気温 がありません");
        Ok(())
    }

    #[test]
    fn translates_reader_and_panel_diagnostics_without_rewriting_names() {
        assert_eq!(
            translated("ARCO-ERA5 の Zarr metadata: ERA5 の公開データを取得できません。"),
            "ARCO-ERA5 Zarr metadata: Could not fetch public ERA5 data."
        );
        let ja = "気圧.grib2: GRIB 気温 2025-01-01 06:00Z の同一面が重複しています。@ 32 / @ 160";
        assert_eq!(
            translated(ja),
            "気圧.grib2: Duplicate GRIB field for 気温 2025-01-01 06:00Z at byte offsets 32 and 160"
        );
        assert_eq!(
            translated("切断中です  接続が閉じました"),
            "Disconnected. Connection closed"
        );
        assert_eq!(
            translated("収録期間は2001〜2020年です。基準期間を変更してください"),
            "Data cover 2001 to 2020. Change the reference period."
        );
        let gif = crate::movie::gif_delays(0.).unwrap_err().to_string();
        assert_eq!(
            gif,
            "GIF の表示時間は1コマあたり0.01〜655.35秒で指定してください"
        );
        assert_eq!(
            translated(&gif),
            "GIF frame duration must be between 0.01 and 655.35 seconds"
        );
    }
}
