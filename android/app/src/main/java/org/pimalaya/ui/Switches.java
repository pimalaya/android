package org.pimalaya.ui;

import android.content.Context;
import android.widget.Switch;
import org.pimalaya.R;

/**
 * A switch in the palette.
 *
 * <p>DeviceDefault colours its switch from the wallpaper from Android 12 on,
 * and its switch style is private, so no theme can restyle it: each switch
 * takes its track and thumb here. On, the accent under a thumb of the text on
 * it; off, a ringed white track under the secondary ink.
 */
public final class Switches {
    private Switches() {}

    /** A new switch, in the palette. */
    public static Switch of(Context context) {
        Switch toggle = new Switch(context);
        toggle.setThumbDrawable(context.getDrawable(R.drawable.switch_thumb));
        toggle.setThumbTintList(null);
        toggle.setTrackDrawable(context.getDrawable(R.drawable.switch_track));
        toggle.setTrackTintList(null);
        toggle.setSwitchMinWidth(
                context.getResources().getDimensionPixelSize(R.dimen.switch_width));
        return toggle;
    }
}
