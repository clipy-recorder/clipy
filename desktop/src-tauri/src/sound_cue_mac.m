// Plays Clipy's cues inside the app, so a cue starts without launching a
// process (`afplay`) and opening a file each time.
//
// One AVAudioPlayer per cue, made from the cue's bytes the first time and
// kept. Every call goes through one serial queue, so two cues fired at once
// never build or touch the same player together. No delegate is set, so
// playback needs no run loop on the calling thread.

#import <AVFAudio/AVFAudio.h>
#import <Foundation/Foundation.h>

static NSMutableDictionary<NSNumber *, AVAudioPlayer *> *clipy_cue_players;
static dispatch_queue_t clipy_cue_queue;

static void clipy_cue_init(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        clipy_cue_players = [NSMutableDictionary dictionary];
        clipy_cue_queue = dispatch_queue_create("online.clipy.cues", DISPATCH_QUEUE_SERIAL);
    });
}

// Runs on `clipy_cue_queue`. `bytes` is the cue's WAV built into the binary,
// which lives as long as the process, so the data does not copy it.
static AVAudioPlayer *clipy_cue_player(int cue, const unsigned char *bytes, size_t len) {
    NSNumber *key = @(cue);
    AVAudioPlayer *player = clipy_cue_players[key];
    if (player != nil) {
        return player;
    }
    NSData *data = [NSData dataWithBytesNoCopy:(void *)bytes length:len freeWhenDone:NO];
    NSError *error = nil;
    player = [[AVAudioPlayer alloc] initWithData:data error:&error];
    if (player == nil) {
        return nil;
    }
    [player prepareToPlay];
    clipy_cue_players[key] = player;
    return player;
}

// Builds the cue's player without playing it. Returns 1 when it is ready.
int clipy_cue_load(int cue, const unsigned char *bytes, size_t len) {
    if (bytes == NULL || len == 0) {
        return 0;
    }
    clipy_cue_init();
    __block int ok = 0;
    dispatch_sync(clipy_cue_queue, ^{
        @autoreleasepool {
            ok = clipy_cue_player(cue, bytes, len) != nil ? 1 : 0;
        }
    });
    return ok;
}

// Plays the cue from its start at `volume` (0 to 1). Returns 1 when playback
// started, 0 when the caller should fall back to another player.
int clipy_cue_play(int cue, const unsigned char *bytes, size_t len, float volume) {
    if (bytes == NULL || len == 0) {
        return 0;
    }
    clipy_cue_init();
    __block int ok = 0;
    dispatch_sync(clipy_cue_queue, ^{
        @autoreleasepool {
            AVAudioPlayer *player = clipy_cue_player(cue, bytes, len);
            if (player == nil) {
                return;
            }
            player.volume = volume;
            player.currentTime = 0;
            ok = [player play] ? 1 : 0;
        }
    });
    return ok;
}
