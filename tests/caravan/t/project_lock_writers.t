# caravan: every command that rewrites cpanfile.snapshot takes the project's lock (.caravan/lock)
# that install takes, and so does `caravan test-deps`, which reads it: it and `caravan audit
# --fix` (it updates) wait for an install of the project to finish. `caravan audit`
# without --fix only reads, and doesn't wait.
use strict;
use Test::More;
use Fcntl qw(:flock);
use Time::HiRes qw(time sleep);
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli(clean => 1);
$app->write_cpanfile("requires 'Try::Tiny', '== 0.31';\n");
$app->run_ok("install");
my $lockfile = $app->dir->child('.caravan/lock');
ok -e $lockfile, "install made the lock file";

# another caravan's install, played by a process that holds the lock for a while
sub hold_lock {
    my $secs = shift;
    my $ready = $app->dir->child('locked');
    $ready->remove;
    my $pid = fork // die;
    if (!$pid) {
        open my $fh, '>>', "$lockfile" or die "$lockfile: $!";
        flock $fh, LOCK_EX or die;
        open my $r, '>', "$ready" or die; close $r;
        sleep $secs;
        exit 0;
    }
    sleep 0.05 until -e $ready;
    $pid;
}

for my $cmd (["test-deps"], ["audit", "fix"], ["audit", "ack", "CPANSA-Nope-1", "--reason", "r", "--offline"]) {
    my $pid = hold_lock(2);
    my $t = time;
    $app->run(@$cmd);
    my $took = time - $t;
    waitpid $pid, 0;
    like $app->stderr, qr/waiting for another caravan to finish installing this project/, "caravan @$cmd waits for the lock" or diag $app->stderr;
    cmp_ok $took, '>=', 1.5, "caravan @$cmd ran once the lock was let go";
}

{
    my $pid = hold_lock(2);
    $app->run("audit", "--offline");
    unlike $app->stderr, qr/waiting for another caravan/, "caravan audit (no fix) doesn't wait";
    kill 'TERM', $pid;
    waitpid $pid, 0;
}

done_testing;
