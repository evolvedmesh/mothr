package dev.gpui.mobile;

import android.app.Activity;
import android.content.Context;
import android.text.Editable;
import android.text.InputType;
import android.text.Selection;
import android.text.TextWatcher;
import android.view.KeyEvent;
import android.view.ViewGroup;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputConnectionWrapper;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;

/**
 * Gives GPUI's focused text input to the keyboard.
 *
 * Keyboards talk to a view, so there is a hidden EditText that holds the same text and selection
 * as the input GPUI draws. Whatever a keyboard does to it (typing, correcting a word, sliding the
 * caret along the space bar, dictation, pasting from its clipboard) is found by comparing the text
 * before and after, and sent to GPUI as one edit. The Rust half, text_input.rs, does the reverse.
 */
public class GpuiInputActivity extends Activity {
    // The kinds of nativeIme; text_input.rs has the same list.
    private static final int COMPOSE = 0, COMMIT = 1, DELETE_UNITS = 2, DELETE_POINTS = 3,
            ESCAPE = 4, CLOSED = 5, EDIT = 6, ACTION = 7;

    private Mirror input;

    /**
     * The system closed the keyboard while a text field kept focus. On Android 13+ its Back never
     * arrives as a key, so onKeyPreIme below can't tell; the activity sees it in the insets. The
     * next tap on the field brings the keyboard back.
     */
    protected void gpuiKeyboardClosed() {
        if (input != null) input.tell(CLOSED, "", 0, 0);
    }

    /** Whether a text field has the keyboard. */
    protected boolean gpuiIsTyping() {
        return input != null && input.hasFocus();
    }

    /** A text field has the focus, with this text: open the keyboard for it. */
    public void gpuiShowInput(long session, String text, int start, int end, int inputType, int imeOptions, boolean raw) {
        runOnUiThread(() -> {
            if (input == null) {
                input = new Mirror(this);
                input.setAlpha(0f);
                input.setPadding(0, 0, 0, 0);
                addContentView(input, new ViewGroup.LayoutParams(1, 1));
            }
            input.setUp(session, text, start, end, inputType, imeOptions, raw);
            input.requestFocus();
            keyboards().restartInput(input);
            keyboards().showSoftInput(input, InputMethodManager.SHOW_IMPLICIT);
        });
    }

    /** GPUI changed the field: a tap moved the caret, or its text was replaced. */
    public void gpuiUpdateInput(long session, String text, int start, int end) {
        runOnUiThread(() -> {
            if (input == null) return;
            // What the keyboard was composing is not there any more.
            if (input.follow(session, text, start, end)) keyboards().restartInput(input);
            else keyboards().updateSelection(input, start, end, -1, -1);
        });
    }

    public void gpuiHideKeyboard(long session) {
        runOnUiThread(() -> {
            if (input == null) return;
            input.follow(session, "", 0, 0);
            keyboards().hideSoftInputFromWindow(input.getWindowToken(), 0);
            input.clearFocus();
        });
    }

    public void gpuiResetComposition(long session) {
        runOnUiThread(() -> {
            if (input == null) return;
            input.follow(session, "", 0, 0);
            keyboards().restartInput(input);
        });
    }

    private InputMethodManager keyboards() {
        return (InputMethodManager) getSystemService(INPUT_METHOD_SERVICE);
    }

    private static final class Mirror extends EditText {
        private long session;
        /** GPUI's input holds no document (a terminal): it gets the keys, and nothing stays here. */
        private boolean raw;
        /** Changes in progress; they are told when the outermost one is over. */
        private int depth;
        /** A raw input is composing. */
        private boolean marked;
        /** What GPUI has. */
        private String told = "";
        private int toldStart, toldEnd;
        /** The superclass's constructor calls back before this class is set up. */
        private final boolean ready;

        Mirror(Context context) {
            super(context);
            ready = true;
            addTextChangedListener(new TextWatcher() {
                public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
                public void onTextChanged(CharSequence s, int start, int before, int count) {}
                public void afterTextChanged(Editable text) {
                    // Hardware keyboards and the keyboard's own Paste edit the view directly.
                    if (depth == 0) { depth++; endEdit(); }
                }
            });
        }

        void tell(int kind, String text, int start, int end) {
            nativeIme(session, kind, text, start, end, toldStart, toldEnd);
        }

        void setUp(long nextSession, String text, int start, int end, int inputType, int imeOptions, boolean isRaw) {
            raw = isRaw;
            depth++;
            // Setting a type also resets how the text is shown, which nobody sees: keep a
            // single line from turning line breaks into spaces.
            setRawInputType(inputType);
            setSingleLine(false);
            setRawInputType(inputType);
            setImeOptions(imeOptions);
            depth--;
            follow(nextSession, text, start, end);
        }

        /** Take GPUI's text and selection. Returns whether the text was another one. */
        boolean follow(long nextSession, String text, int start, int end) {
            depth++;
            Editable mine = getText();
            boolean differs = !text.contentEquals(mine);
            if (differs) {
                int[] change = change(mine.toString(), text);
                mine.replace(change[0], change[1], text, change[0], change[2]);
            }
            BaseInputConnection.removeComposingSpans(mine);
            int length = mine.length();
            Selection.setSelection(mine, Math.min(start, length), Math.min(end, length));
            told = text;
            toldStart = start;
            toldEnd = end;
            marked = false;
            session = nextSession;
            depth = 0;
            return differs;
        }

        /** The part of `before` that is different in `after`: {start, end in before, end in after}. */
        private static int[] change(String before, String after) {
            int most = Math.min(before.length(), after.length());
            int start = 0;
            while (start < most && before.charAt(start) == after.charAt(start)) start++;
            // Never half of a surrogate pair.
            if (start > 0 && Character.isHighSurrogate(before.charAt(start - 1))) start--;
            int tail = 0;
            while (tail < most - start
                    && before.charAt(before.length() - 1 - tail) == after.charAt(after.length() - 1 - tail)) tail++;
            if (tail > 0 && Character.isLowSurrogate(before.charAt(before.length() - tail))) tail--;
            return new int[] {start, before.length() - tail, after.length() - tail};
        }

        private void endEdit() {
            if (--depth > 0) return;
            depth = 0;
            if (raw) tellKeys();
            else tellEdit();
        }

        private void tellEdit() {
            String text = getText().toString();
            int start = Math.max(0, getSelectionStart()), end = Math.max(0, getSelectionEnd());
            if (start > end) { int swap = start; start = end; end = swap; }
            if (text.equals(told)) {
                if (start == toldStart && end == toldEnd) return;
                toldStart = start;
                toldEnd = end;
                tell(EDIT, "", start, start);
                return;
            }
            int[] change = change(told, text);
            told = text;
            toldStart = start;
            toldEnd = end;
            tell(EDIT, text.substring(change[0], change[2]), change[0], change[1]);
        }

        private void tellKeys() {
            Editable text = getText();
            boolean composing = BaseInputConnection.getComposingSpanStart(text) >= 0;
            if (!composing && !marked && text.length() == 0) return;
            tell(composing ? COMPOSE : COMMIT, text.toString(),
                    Math.max(0, Selection.getSelectionStart(text)),
                    Math.max(0, Selection.getSelectionEnd(text)));
            marked = composing;
            if (!composing) {
                depth++;
                text.clear();
                depth--;
            }
        }

        @Override protected void onSelectionChanged(int start, int end) {
            super.onSelectionChanged(start, end);
            // The keyboard's Select all, and its text editing pad.
            if (ready && depth == 0 && !raw) { depth++; endEdit(); }
        }

        /** Nobody sees this view: no spell checker underlines, no selection handles of its own. */
        @Override public boolean isSuggestionsEnabled() {
            return false;
        }

        @Override public boolean onKeyDown(int code, KeyEvent event) {
            if (raw && code == KeyEvent.KEYCODE_DEL && getText().length() == 0 && !marked) {
                tell(DELETE_POINTS, "", 1, 0);
                return true;
            }
            return super.onKeyDown(code, event);
        }

        @Override public boolean onKeyPreIme(int code, KeyEvent event) {
            if (code == KeyEvent.KEYCODE_BACK && event.getAction() == KeyEvent.ACTION_UP) {
                tell(CLOSED, "", 0, 0);
            }
            return super.onKeyPreIme(code, event);
        }

        private boolean startsNewLine() {
            return raw || (getInputType() & InputType.TYPE_TEXT_FLAG_MULTI_LINE) != 0;
        }

        /** The action key of a field with one line: Search, Go, Done. */
        private void act(int action) {
            tell(ACTION, "", 0, 0);
            if (action != EditorInfo.IME_ACTION_NEXT && action != EditorInfo.IME_ACTION_PREVIOUS) {
                ((InputMethodManager) getContext().getSystemService(INPUT_METHOD_SERVICE))
                        .hideSoftInputFromWindow(getWindowToken(), 0);
            }
        }

        @Override public InputConnection onCreateInputConnection(EditorInfo info) {
            InputConnection connection = super.onCreateInputConnection(info);
            return connection == null ? null : new Connection(connection);
        }

        /** Tells of each thing the keyboard does once, when it is complete. */
        private final class Connection extends InputConnectionWrapper {
            Connection(InputConnection connection) {
                super(connection, false);
            }

            @Override public boolean beginBatchEdit() {
                depth++;
                return super.beginBatchEdit();
            }

            @Override public boolean endBatchEdit() {
                boolean result = super.endBatchEdit();
                if (depth > 0) endEdit();
                return result;
            }

            @Override public boolean setComposingText(CharSequence text, int cursor) {
                depth++;
                try { return super.setComposingText(text, cursor); }
                finally { endEdit(); }
            }

            @Override public boolean setComposingRegion(int start, int end) {
                depth++;
                try { return super.setComposingRegion(start, end); }
                finally { endEdit(); }
            }

            @Override public boolean finishComposingText() {
                depth++;
                try { return super.finishComposingText(); }
                finally { endEdit(); }
            }

            @Override public boolean commitText(CharSequence text, int cursor) {
                depth++;
                try { return super.commitText(text, cursor); }
                finally { endEdit(); }
            }

            @Override public boolean setSelection(int start, int end) {
                depth++;
                try { return super.setSelection(start, end); }
                finally { endEdit(); }
            }

            @Override public boolean deleteSurroundingText(int before, int after) {
                if (raw && getText().length() == 0 && !marked) {
                    tell(DELETE_UNITS, "", before, after);
                    return true;
                }
                depth++;
                try { return super.deleteSurroundingText(before, after); }
                finally { endEdit(); }
            }

            @Override public boolean deleteSurroundingTextInCodePoints(int before, int after) {
                if (raw && getText().length() == 0 && !marked) {
                    tell(DELETE_POINTS, "", before, after);
                    return true;
                }
                depth++;
                try { return super.deleteSurroundingTextInCodePoints(before, after); }
                finally { endEdit(); }
            }

            @Override public boolean performContextMenuAction(int id) {
                depth++;
                try { return super.performContextMenuAction(id); }
                finally { endEdit(); }
            }

            @Override public boolean sendKeyEvent(KeyEvent event) {
                boolean down = event.getAction() == KeyEvent.ACTION_DOWN;
                switch (event.getKeyCode()) {
                    case KeyEvent.KEYCODE_DEL:
                        if (down) deleteBackwards();
                        return true;
                    case KeyEvent.KEYCODE_ENTER:
                        if (!down) return true;
                        if (startsNewLine()) return commitText("\n", 1);
                        act(EditorInfo.IME_ACTION_DONE);
                        return true;
                    default:
                        return super.sendKeyEvent(event);
                }
            }

            /** The Delete key: the selection, or the character before the caret. */
            private void deleteBackwards() {
                int start = getSelectionStart(), end = getSelectionEnd();
                if (start != end) {
                    commitText("", 1);
                } else {
                    deleteSurroundingTextInCodePoints(1, 0);
                }
            }

            @Override public boolean performEditorAction(int action) {
                if (raw && action == EditorInfo.IME_ACTION_DONE) {
                    finishComposingText();
                    tell(ESCAPE, "", 0, 0);
                    return true;
                }
                if (startsNewLine()) return commitText("\n", 1);
                finishComposingText();
                act(action);
                return true;
            }
        }
    }

    /** `start` to `end` is what an edit replaced, the last two are the selection after it. */
    private static native void nativeIme(long session, int kind, String text, int start, int end, int selectionStart, int selectionEnd);
}
