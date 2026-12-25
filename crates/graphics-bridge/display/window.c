#include <SDL3/SDL.h>
#include <arpa/inet.h>
#include <errno.h>
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

static int channel = -1;

static int send_all(const void *data, size_t len) {
    const unsigned char *p = data;
    while (len) {
        ssize_t n = write(channel, p, len);
        if (n < 0) {
            if (errno == EINTR) continue;
            return 0;
        }
        if (n == 0) return 0;
        p += n;
        len -= (size_t)n;
    }
    return 1;
}

static bool command(unsigned char op, int x, int y) {
    uint32_t args[] = {htonl((uint32_t)x), htonl((uint32_t)y)};
    unsigned char packet[9] = {op};
    memcpy(packet + 1, args, sizeof(args));
    return send_all(packet, sizeof(packet));
}

static int connect_socket(const char *path) {
    struct sockaddr_un addr;
    if (strlen(path) >= sizeof(addr.sun_path)) return -1;
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (fd < 0) return -1;
    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    strcpy(addr.sun_path, path);
    if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) < 0) {
        close(fd);
        return -1;
    }
    return fd;
}

static void dump_frame(const char *path, const unsigned char *pixels,
                       int width, int height, int pitch) {
    FILE *out = fopen(path, "wb");
    if (!out) return;
    fprintf(out, "P6\n%d %d\n255\n", width, height);
    for (int y = 0; y < height; y++) {
        const unsigned char *row = pixels + (size_t)y * (size_t)pitch;
        for (int x = 0; x < width; x++) {
            fputc(row[x * 4 + 0], out);
            fputc(row[x * 4 + 1], out);
            fputc(row[x * 4 + 2], out);
        }
    }
    fclose(out);
}

static int android_key(SDL_Keycode key) {
    if (key >= SDLK_A && key <= SDLK_Z) return 29 + key - SDLK_A;
    if (key >= SDLK_0 && key <= SDLK_9) return 7 + key - SDLK_0;
    switch (key) {
        case SDLK_ESCAPE: return 4;
        case SDLK_RETURN: return 66;
        case SDLK_BACKSPACE: return 67;
        case SDLK_TAB: return 61;
        case SDLK_SPACE: return 62;
        case SDLK_UP: return 19;
        case SDLK_DOWN: return 20;
        case SDLK_LEFT: return 21;
        case SDLK_RIGHT: return 22;
        case SDLK_PERIOD: return 56;
        case SDLK_LSHIFT: return 59;
        case SDLK_RSHIFT: return 60;
        default: return 0;
    }
}

static int to_guest(int value, int window, int frame) {
    if (window <= 0 || frame <= 0) return value;
    long scaled = (long)value * (long)frame / (long)window;
    if (scaled < 0) scaled = 0;
    if (scaled >= frame) scaled = frame - 1;
    return (int)scaled;
}

int anr_window_main(int argc, char **argv) {
    if (argc != 3) return 2;
    signal(SIGPIPE, SIG_IGN);
    channel = connect_socket(argv[2]);
    if (channel < 0) {
        fprintf(stderr, "display socket connection failed: %s\n", strerror(errno));
        return 1;
    }
    SDL_SetHint(SDL_HINT_VIDEO_DRIVER, "wayland");
    SDL_SetHint(SDL_HINT_APP_ID, argv[1]);
    if (!SDL_Init(SDL_INIT_VIDEO)) goto fail;
    SDL_Window *window;
    SDL_Renderer *renderer;
    if (!SDL_CreateWindowAndRenderer(argv[1], 800, 600, SDL_WINDOW_RESIZABLE,
                                     &window, &renderer)) goto fail;
    SDL_SetWindowMinimumSize(window, 128, 128);
    SDL_SetWindowMaximumSize(window, 4096, 4096);
    SDL_Texture *texture = NULL;
    int w = 800, h = 600, fw = 0, fh = 0;
    bool pressed = false;
    int64_t started = SDL_GetTicks();
    uint64_t frames = 0, bytes_billed = 0;
    struct pollfd stream = {channel, POLLIN, 0};
    uint32_t header[4];
    void *pixels = NULL;
    size_t used = 0, bytes = 0;
    for (;;) {
        SDL_Event e;
        while (SDL_PollEvent(&e)) {
            switch (e.type) {
                case SDL_EVENT_QUIT:
                case SDL_EVENT_WINDOW_CLOSE_REQUESTED: goto done;
                case SDL_EVENT_WINDOW_RESIZED:
                    w = e.window.data1;
                    h = e.window.data2;
                    break;
                case SDL_EVENT_KEY_DOWN:
                case SDL_EVENT_KEY_UP: {
                    int key = android_key(e.key.key);
                    if (key && !command(4, !e.key.down, key)) goto fail;
                    break;
                }
                case SDL_EVENT_MOUSE_BUTTON_DOWN:
                case SDL_EVENT_MOUSE_BUTTON_UP:
                    if (e.button.button != SDL_BUTTON_LEFT) break;
                    pressed = e.button.down;
                    if (!command(!pressed,
                                 to_guest(e.button.x, w, fw),
                                 to_guest(e.button.y, h, fh))) goto fail;
                    break;
                case SDL_EVENT_MOUSE_MOTION:
                    if (pressed && !command(2,
                                            to_guest(e.motion.x, w, fw),
                                            to_guest(e.motion.y, h, fh))) goto fail;
                    break;
            }
        }
        int ready = poll(&stream, 1, 16);
        if (ready < 0) {
            if (errno == EINTR) continue;
            goto fail;
        }
        if (!ready) continue;
        if (stream.revents & (POLLHUP | POLLERR | POLLNVAL)) goto fail;
        char *target = bytes ? (char *)pixels : (char *)header;
        size_t want = bytes ? bytes : sizeof(header);
        ssize_t n = read(channel, target + used, want - used);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) goto fail;
        used += (size_t)n;
        if (used != want) continue;
        used = 0;
        int width = (int)ntohl(header[1]), height = (int)ntohl(header[2]);
        int pitch = (int)ntohl(header[3]);
        if (!bytes) {
            if (width < 128 || height < 128 || width > 4096 || height > 4096 ||
                pitch < width * 4 || pitch > 32768) goto fail;
            bytes = (size_t)(height - 1) * (size_t)pitch + (size_t)width * 4;
            void *next = SDL_realloc(pixels, bytes);
            if (!next) goto fail;
            pixels = next;
            continue;
        }
        bytes = 0;
        if (fw != width || fh != height) {
            if (texture) SDL_DestroyTexture(texture);
            fw = width;
            fh = height;
            texture = SDL_CreateTexture(renderer, SDL_PIXELFORMAT_RGBA32,
                                        SDL_TEXTUREACCESS_STREAMING, fw, fh);
            if (!texture) goto fail;
            SDL_SetTextureBlendMode(texture, SDL_BLENDMODE_NONE);
            fprintf(stderr, "%s display=%u frame=%dx%d\n", argv[1], ntohl(header[0]), fw, fh);
        }
        if (!SDL_UpdateTexture(texture, NULL, pixels, pitch) ||
            !SDL_RenderTexture(renderer, texture, NULL, NULL) || !SDL_RenderPresent(renderer)) goto fail;
        {
            const char *dump_path = getenv("ANR_WINDOW_DUMP");
            if (dump_path && *dump_path)
                dump_frame(dump_path, pixels, width, height, pitch);
        }
        frames++;
        bytes_billed += (uint64_t)width * (uint64_t)height * 4;
    }
done:
    if (frames) {
        int64_t elapsed = SDL_GetTicks() - started;
        if (elapsed > 0) {
            fprintf(stderr, "%s frames=%llu bytes=%llu elapsed_ms=%lld\n", argv[1],
                    (unsigned long long)frames, (unsigned long long)bytes_billed,
                    (long long)elapsed);
        }
    }
    SDL_free(pixels);
    if (texture) SDL_DestroyTexture(texture);
    SDL_Quit();
    close(channel);
    return 0;
fail:
    fprintf(stderr, "display stream or renderer failed: %s\n", SDL_GetError());
    SDL_Quit();
    if (channel >= 0) close(channel);
    return 1;
}
