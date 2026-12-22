package org.pimalaya.ui;

import android.content.Context;
import android.graphics.Typeface;
import android.widget.TextView;
import org.pimalaya.R;

/** The type of what is drawn in code, as styles.xml has it for layouts. */
public final class Faces {
    /** Weight 500, for a label, a name or a tag: Roboto's, never a title's. */
    public static final Typeface MEDIUM = Typeface.create("sans-serif-medium", Typeface.NORMAL);

    /** Draws {@code view} as a title: Bricolage Grotesque (style Title). */
    public static void title(TextView view) {
        view.setTypeface(view.getResources().getFont(R.font.bricolage_grotesque));
        view.setLetterSpacing(-0.012f);
    }

    /** The secondary tone of a row stepping back, else its own. */
    public static int ink(Context context, boolean back) {
        return context.getColor(back ? R.color.ink_secondary : R.color.ink);
    }

    private Faces() {}
}
