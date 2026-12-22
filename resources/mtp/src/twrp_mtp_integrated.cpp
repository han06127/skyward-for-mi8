// Start TWRP's MTP server before USB is enumerated, with no storage yet.
// Once /sdcard is mounted (data opened), tell the server to add it through
// TWRP's own storage pipe, so the computer sees the storage without a replug.
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <pthread.h>
#include <signal.h>
#include <string>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

#define MTP_MESSAGE_ADD_STORAGE 1
struct mtpmsg {
    int message_type;
    unsigned int storage_id;
    char display[1024];
    char path[1024];
    uint64_t maxFileSize;
};

// Real class has a few non-virtual data members; reserve room for them.
class twrpMtp {
public:
    explicit twrpMtp(int debug_enabled = 0);
    pthread_t threadserver(void);
    pid_t forkserver(int mtp_pipe[2]);
    void addStorage(std::string display, std::string path, int mtpid, uint64_t maxFileSize);
private:
    unsigned char opaque[128];
};

int main() {
    // Let waitpid notice a dead server and let init restart this service.
    signal(SIGPIPE, SIG_IGN);
    // The kernel's MTP misc device is created at init; wait for it, then
    // start the server even though the USB gadget is not configured yet.
    while (access("/dev/mtp_usb", W_OK) != 0) usleep(100000);

    twrpMtp* mtp = new twrpMtp(0);
    int pipefd[2];
    if (pipe(pipefd) != 0) {
        perror("pipe");
        return 1;
    }
    pid_t pid = mtp->forkserver(pipefd);
    if (pid < 0) {
        perror("forkserver");
        return 1;
    }
    if (pid == 0) {
        // forkserver's child starts the server and never returns here, but
        // guard in case it does.
        _exit(0);
    }
    close(pipefd[0]);

    // Offer internal storage exactly while Skyward has data open and file
    // transfer is allowed to offer it. Skyward can withdraw the offer before
    // wiping or installing; the TWRP server then removes the storage.
    bool added = false;
    for (;;) {
        int status;
        if (waitpid(pid, &status, WNOHANG) == pid) {
            return 1;
        }
        bool want = access("/tmp/skyward-data-open", F_OK) == 0
                 && access("/tmp/skyward-mtp-offer", F_OK) == 0;
        if (want != added) {
            mtpmsg msg;
            memset(&msg, 0, sizeof(msg));
            msg.storage_id = 1;
            msg.maxFileSize = 0;
            if (want) {
                msg.message_type = MTP_MESSAGE_ADD_STORAGE;
                strncpy(msg.display, "Internal storage", sizeof(msg.display) - 1);
                strncpy(msg.path, "/sdcard", sizeof(msg.path) - 1);
            } else {
                msg.message_type = 2; // MTP_MESSAGE_REMOVE_STORAGE
            }
            ssize_t wrote = write(pipefd[1], &msg, sizeof(msg));
            if (wrote == static_cast<ssize_t>(sizeof(msg))) {
                added = want;
            } else {
                perror("write mtpmsg");
                usleep(200000);
            }
        }
        usleep(200000);
    }
}
