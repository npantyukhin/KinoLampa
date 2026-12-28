package com.kusanagitsurugi.kinolampa;

import android.Manifest;
import android.app.AlertDialog;
import android.app.NativeActivity;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Bundle;
import android.speech.RecognitionListener;
import android.speech.RecognizerIntent;
import android.speech.SpeechRecognizer;
import android.text.InputType;
import android.view.KeyEvent;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import android.widget.Toast;
import java.util.ArrayList;

public class MainActivity extends NativeActivity {
    static {
        System.loadLibrary("kinolampa_android");
    }

    private static final int REQ_RECORD_AUDIO = 4002;
    private static final int REQ_PLAYER = 4003;
    private SpeechRecognizer speechRecognizer;
    private AlertDialog voiceDialog;
    private String activeMediaKey = "";

    public static native void nativeBindActivity(MainActivity activity);
    public static native void onNativeSearchText(String query);
    public static native void onNativeSettingsInput(String tag, String value);
    public static native boolean onNativePlayerResult(String mediaKey, double positionSec, double durationSec);

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        nativeBindActivity(this);
    }

    @Override
    protected void onDestroy() {
        cleanupVoice();
        super.onDestroy();
    }

    private void cleanupVoice() {
        if (voiceDialog != null) {
            try { voiceDialog.dismiss(); } catch (Exception ignored) {}
            voiceDialog = null;
        }
        if (speechRecognizer != null) {
            try { speechRecognizer.destroy(); } catch (Exception ignored) {}
            speechRecognizer = null;
        }
    }

    public void openNativeSearchDialog(final String initialQuery) {
        runOnUiThread(() -> {
            final EditText input = new EditText(this);
            input.setSingleLine(true);
            input.setTextColor(0xFFFFFFFF);
            input.setHintTextColor(0xFF9AA0B4);
            input.setBackgroundColor(0xFF10131C);
            input.setPadding(32, 24, 32, 24);
            input.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
            input.setImeOptions(EditorInfo.IME_ACTION_SEARCH);
            input.setHint("Название фильма или сериала");
            if (initialQuery != null && !initialQuery.isEmpty()) {
                input.setText(initialQuery);
                input.setSelection(initialQuery.length());
            }

            final AlertDialog dialog = new AlertDialog.Builder(this, android.R.style.Theme_DeviceDefault_Dialog_Alert)
                    .setTitle("Поиск")
                    .setView(input)
                    .setPositiveButton("Найти", (d, w) -> {
                        String q = input.getText().toString().trim();
                        onNativeSearchText(q);
                    })
                    .setNeutralButton("Голос", (d, w) -> startVoiceSearch())
                    .setNegativeButton("Отмена", null)
                    .create();

            input.setOnEditorActionListener((v, actionId, event) -> {
                boolean isEnter = event != null && event.getKeyCode() == KeyEvent.KEYCODE_ENTER && event.getAction() == KeyEvent.ACTION_DOWN;
                if (actionId == EditorInfo.IME_ACTION_SEARCH || actionId == EditorInfo.IME_ACTION_DONE || isEnter) {
                    String q = input.getText().toString().trim();
                    dialog.dismiss();
                    onNativeSearchText(q);
                    return true;
                }
                return false;
            });

            if (dialog.getWindow() != null) {
                dialog.getWindow().setBackgroundDrawable(new android.graphics.drawable.ColorDrawable(0xFF181B26));
                dialog.getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_VISIBLE);
            }
            dialog.show();
            input.requestFocus();
            input.postDelayed(() -> {
                InputMethodManager imm = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
                if (imm != null) {
                    imm.showSoftInput(input, InputMethodManager.SHOW_IMPLICIT);
                }
            }, 120);
        });
    }

    public void openNativeInputDialog(final String tag, final String title, final String initialValue) {
        runOnUiThread(() -> {
            final EditText input = new EditText(this);
            input.setSingleLine(true);
            input.setTextColor(0xFFFFFFFF);
            input.setHintTextColor(0xFF9AA0B4);
            input.setBackgroundColor(0xFF10131C);
            input.setPadding(32, 24, 32, 24);
            input.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
            input.setImeOptions(EditorInfo.IME_ACTION_DONE);
            if (initialValue != null && !initialValue.isEmpty()) {
                input.setText(initialValue);
                input.setSelection(initialValue.length());
            }

            final AlertDialog dialog = new AlertDialog.Builder(this, android.R.style.Theme_DeviceDefault_Dialog_Alert)
                    .setTitle(title != null ? title : "Ввод")
                    .setView(input)
                    .setPositiveButton("Применить", (d, w) -> {
                        String val = input.getText().toString().trim();
                        onNativeSettingsInput(tag, val);
                    })
                    .setNegativeButton("Отмена", null)
                    .create();

            input.setOnEditorActionListener((v, actionId, event) -> {
                boolean isEnter = event != null && event.getKeyCode() == KeyEvent.KEYCODE_ENTER && event.getAction() == KeyEvent.ACTION_DOWN;
                if (actionId == EditorInfo.IME_ACTION_DONE || isEnter) {
                    String val = input.getText().toString().trim();
                    dialog.dismiss();
                    onNativeSettingsInput(tag, val);
                    return true;
                }
                return false;
            });

            if (dialog.getWindow() != null) {
                dialog.getWindow().setBackgroundDrawable(new android.graphics.drawable.ColorDrawable(0xFF181B26));
                dialog.getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_VISIBLE);
            }
            dialog.show();
            input.requestFocus();
            input.postDelayed(() -> {
                InputMethodManager imm = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
                if (imm != null) {
                    imm.showSoftInput(input, InputMethodManager.SHOW_IMPLICIT);
                }
            }, 120);
        });
    }

    private static void applyPositionExtras(Intent intent, String pkg, long positionMs) {
        if (positionMs > 5000) {
            if (pkg != null && pkg.contains("vlc")) {
                intent.putExtra("position", positionMs);
            } else {
                intent.putExtra("position", (int) Math.min(positionMs, Integer.MAX_VALUE));
            }
            intent.putExtra("from_start", false);
        }
    }

    public void launchExternalPlayer(final String url, final String title, final String playerPkg, final String mediaKey, final long positionMs) {
        runOnUiThread(() -> {
            activeMediaKey = mediaKey != null ? mediaKey : "";
            getSharedPreferences("kinolampa_player", MODE_PRIVATE).edit()
                    .putString("active_key", activeMediaKey)
                    .putString("active_title", title != null ? title : "")
                    .putBoolean("awaiting", true)
                    .remove("pending_key").commit();
            final Intent intent = new Intent(Intent.ACTION_VIEW);
            intent.setDataAndType(android.net.Uri.parse(url), "video/*");
            intent.putExtra("title", title != null ? title : "");
            intent.putExtra("return_result", true);

            if (playerPkg != null && !playerPkg.trim().isEmpty()) {
                String pkg = playerPkg.trim();
                intent.setPackage(pkg);
                applyPositionExtras(intent, pkg, positionMs);
                try {
                    startActivityForResult(intent, REQ_PLAYER);
                    return;
                } catch (Exception ignored) {
                    intent.setPackage(null);
                }
            }

            try {
                android.content.pm.PackageManager pm = getPackageManager();
                java.util.List<android.content.pm.ResolveInfo> apps = pm.queryIntentActivities(intent, 0);
                if (apps == null || apps.isEmpty()) {
                    Toast.makeText(this, "Видеоплеер не найден", Toast.LENGTH_SHORT).show();
                    return;
                }
                if (apps.size() == 1) {
                    String pkg = apps.get(0).activityInfo.packageName;
                    intent.setPackage(pkg);
                    applyPositionExtras(intent, pkg, positionMs);
                    startActivityForResult(intent, REQ_PLAYER);
                    return;
                }
                final String[] labels = new String[apps.size()];
                final String[] pkgs = new String[apps.size()];
                for (int i = 0; i < apps.size(); i++) {
                    android.content.pm.ResolveInfo ri = apps.get(i);
                    labels[i] = ri.loadLabel(pm).toString();
                    pkgs[i] = ri.activityInfo.packageName;
                }
                AlertDialog dlg = new AlertDialog.Builder(this, android.R.style.Theme_DeviceDefault_Dialog_Alert)
                        .setTitle("Выберите плеер")
                        .setItems(labels, (d, which) -> {
                            String chosen = pkgs[which];
                            intent.setPackage(chosen);
                            applyPositionExtras(intent, chosen, positionMs);
                            try {
                                startActivityForResult(intent, REQ_PLAYER);
                            } catch (Exception e) {
                                Toast.makeText(this, "Не удалось открыть плеер: " + e.getMessage(), Toast.LENGTH_SHORT).show();
                            }
                        })
                        .setNegativeButton("Отмена", null)
                        .create();
                if (dlg.getWindow() != null) {
                    dlg.getWindow().setBackgroundDrawable(new android.graphics.drawable.ColorDrawable(0xFF181B26));
                }
                dlg.show();
            } catch (Exception e) {
                Toast.makeText(this, "Не удалось открыть плеер: " + e.getMessage(), Toast.LENGTH_SHORT).show();
            }
        });
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQ_PLAYER && activeMediaKey.isEmpty()) {
            activeMediaKey = getSharedPreferences("kinolampa_player", MODE_PRIVATE).getString("active_key", "");
        }
        if (requestCode == REQ_PLAYER && data != null && data.getExtras() != null) {
            Bundle extras = data.getExtras();
            double posSec = 0.0;
            double durSec = 0.0;
            Object posObj = extras.get("position");
            if (!(posObj instanceof Number)) {
                posObj = extras.get("extra_position");
            }
            if (posObj instanceof Number) {
                posSec = ((Number) posObj).doubleValue() / 1000.0;
            }
            Object durObj = extras.get("duration");
            if (!(durObj instanceof Number)) {
                durObj = extras.get("extra_duration");
            }
            if (durObj instanceof Number) {
                durSec = ((Number) durObj).doubleValue() / 1000.0;
            }
            String endBy = extras.getString("end_by", "");
            if ("playback_completion".equals(endBy) && durSec > 0.0) {
                posSec = durSec;
            }
            if (posSec > 0.0 || durSec > 0.0) {
                android.content.SharedPreferences sp = getSharedPreferences("kinolampa_player", MODE_PRIVATE);
                sp.edit().putString("pending_key", activeMediaKey)
                        .putString("pending_pos", Double.toString(posSec))
                        .putString("pending_dur", Double.toString(durSec))
                        .putBoolean("awaiting", false).commit();
                try {
                    if (onNativePlayerResult(activeMediaKey, posSec, durSec)) {
                        sp.edit().remove("pending_key").remove("pending_pos").remove("pending_dur").commit();
                    }
                } catch (Throwable ignored) {
                }
            }
        }
    }

    public void exitApp() {
        runOnUiThread(() -> {
            cleanupVoice();
            finishAndRemoveTask();
        });
    }

    public void openUrl(final String url) {
        runOnUiThread(() -> {
            try {
                Intent i = new Intent(Intent.ACTION_VIEW, android.net.Uri.parse(url));
                i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                startActivity(i);
            } catch (Exception e) {
                Toast.makeText(this, "Не удалось открыть ссылку: " + e.getMessage(), Toast.LENGTH_SHORT).show();
            }
        });
    }

    public String getDeviceInfo() {
        String abi = (android.os.Build.SUPPORTED_ABIS != null && android.os.Build.SUPPORTED_ABIS.length > 0)
            ? android.os.Build.SUPPORTED_ABIS[0] : "unknown";
        android.util.DisplayMetrics dm = getResources().getDisplayMetrics();
        return android.os.Build.MANUFACTURER + " " + android.os.Build.MODEL
            + " (Android " + android.os.Build.VERSION.RELEASE
            + ", SDK " + android.os.Build.VERSION.SDK_INT
            + ", ABI " + abi
            + ", " + dm.widthPixels + "x" + dm.heightPixels + " dpi=" + dm.densityDpi + ")";
    }

    public void copyToClipboard(final String text) {
        runOnUiThread(() -> {
            try {
                android.content.ClipboardManager cm = (android.content.ClipboardManager) getSystemService(CLIPBOARD_SERVICE);
                if (cm != null) {
                    cm.setPrimaryClip(android.content.ClipData.newPlainText("KinoLampa", text));
                    Toast.makeText(this, "Скопировано: " + text, Toast.LENGTH_SHORT).show();
                }
            } catch (Exception e) {
                Toast.makeText(this, "Не удалось скопировать: " + e.getMessage(), Toast.LENGTH_SHORT).show();
            }
        });
    }

    public void installApkFile(final String relPath) {
        runOnUiThread(() -> {
            try {
                if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O
                        && !getPackageManager().canRequestPackageInstalls()) {
                    Toast.makeText(this, "Разрешите установку из этого источника и нажмите снова", Toast.LENGTH_LONG).show();
                    Intent perm = new Intent(
                            android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                            android.net.Uri.parse("package:" + getPackageName())
                    );
                    perm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                    startActivity(perm);
                    return;
                }
                android.net.Uri uri = android.net.Uri.parse("content://" + getPackageName() + ".apkprovider/" + relPath);
                Intent intent = new Intent(Intent.ACTION_VIEW);
                intent.setDataAndType(uri, "application/vnd.android.package-archive");
                intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK);
                startActivity(intent);
            } catch (Exception e) {
                Toast.makeText(this, "Ошибка установки APK: " + e.getMessage(), Toast.LENGTH_LONG).show();
            }
        });
    }

    public void startVoiceSearch() {
        runOnUiThread(() -> {
            if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
                requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO}, REQ_RECORD_AUDIO);
                return;
            }
            beginSpeechRecognition();
        });
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == REQ_RECORD_AUDIO) {
            if (grantResults.length > 0 && grantResults[0] == PackageManager.PERMISSION_GRANTED) {
                beginSpeechRecognition();
            } else {
                Toast.makeText(this, "Нет разрешения на микрофон", Toast.LENGTH_SHORT).show();
            }
        }
    }

    private void beginSpeechRecognition() {
        cleanupVoice();
        if (!SpeechRecognizer.isRecognitionAvailable(this)) {
            Toast.makeText(this, "Распознавание речи недоступно на устройстве", Toast.LENGTH_SHORT).show();
            return;
        }

        voiceDialog = new AlertDialog.Builder(this, android.R.style.Theme_DeviceDefault_Dialog_Alert)
                .setTitle("Голосовой поиск")
                .setMessage("Подготовка микрофона...")
                .setNegativeButton("Отмена", (d, w) -> cleanupVoice())
                .setOnCancelListener(d -> cleanupVoice())
                .create();
        if (voiceDialog.getWindow() != null) {
            voiceDialog.getWindow().setBackgroundDrawable(new android.graphics.drawable.ColorDrawable(0xFF181B26));
        }
        voiceDialog.show();

        speechRecognizer = SpeechRecognizer.createSpeechRecognizer(this);
        speechRecognizer.setRecognitionListener(new RecognitionListener() {
            @Override
            public void onReadyForSpeech(Bundle params) {
                if (voiceDialog != null) {
                    voiceDialog.setMessage("Говорите название фильма или сериала...");
                }
            }

            @Override public void onBeginningOfSpeech() {}
            @Override public void onRmsChanged(float rmsdB) {}
            @Override public void onBufferReceived(byte[] buffer) {}
            @Override public void onEndOfSpeech() {
                if (voiceDialog != null) {
                    voiceDialog.setMessage("Распознаю...");
                }
            }

            @Override
            public void onError(int error) {
                cleanupVoice();
                String msg;
                switch (error) {
                    case SpeechRecognizer.ERROR_AUDIO: msg = "Ошибка записи с микрофона"; break;
                    case SpeechRecognizer.ERROR_NETWORK:
                    case SpeechRecognizer.ERROR_NETWORK_TIMEOUT: msg = "Нет связи с сервером распознавания речи"; break;
                    case SpeechRecognizer.ERROR_NO_MATCH: msg = "Речь не распознана"; break;
                    case SpeechRecognizer.ERROR_SPEECH_TIMEOUT: msg = "Ничего не услышано"; break;
                    case SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS: msg = "Нет разрешения на микрофон"; break;
                    default: msg = "Ошибка голосового ввода (" + error + ")"; break;
                }
                Toast.makeText(MainActivity.this, msg, Toast.LENGTH_SHORT).show();
            }

            @Override
            public void onResults(Bundle results) {
                ArrayList<String> matches = results != null
                        ? results.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
                        : null;
                cleanupVoice();
                if (matches != null && !matches.isEmpty()) {
                    onNativeSearchText(matches.get(0));
                }
            }

            @Override
            public void onPartialResults(Bundle partialResults) {
                ArrayList<String> matches = partialResults != null
                        ? partialResults.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)
                        : null;
                if (voiceDialog != null && matches != null && !matches.isEmpty()) {
                    voiceDialog.setMessage(matches.get(0));
                }
            }

            @Override public void onEvent(int eventType, Bundle params) {}
        });

        Intent intent = new Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH);
        intent.putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM);
        intent.putExtra(RecognizerIntent.EXTRA_LANGUAGE, "ru-RU");
        intent.putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true);
        intent.putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_COMPLETE_SILENCE_LENGTH_MILLIS, 2500L);
        intent.putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_POSSIBLY_COMPLETE_SILENCE_LENGTH_MILLIS, 2500L);
        intent.putExtra(RecognizerIntent.EXTRA_CALLING_PACKAGE, getPackageName());
        speechRecognizer.startListening(intent);
    }
}
