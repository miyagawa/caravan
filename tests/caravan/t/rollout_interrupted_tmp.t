# caravan: a rollout interrupted by a signal leaves no .local.tmp-<pid> (or .local.old-<pid>)
# next to local/ once the next rollout has run
use strict;
use Test::More;
use File::Temp ();
use Path::Tiny ();
use Time::HiRes ();
use POSIX ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $caravan = Caravan::Test::caravan_bin();
my $src = File::Temp::tempdir(CLEANUP => 1);
# many files, so the copy into the temporary lib takes long enough to interrupt
my $dir = "$src/Caravan-Big-0.01";
system("mkdir", "-p", "$dir/lib/Caravan/Big") == 0 or die;
Path::Tiny->new("$dir/lib/Caravan/Big.pm")->spew("package Caravan::Big;\nour \$VERSION = '0.01';\n1;\n");
Path::Tiny->new("$dir/lib/Caravan/Big/M$_.pm")->spew("package Caravan::Big::M$_;\n1;\n" . ("# filler\n" x 200)) for 1 .. 1500;
Path::Tiny->new("$dir/Makefile.PL")->spew("use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Caravan::Big', VERSION => '0.01');\n");
system("tar", "czf", "$dir.tar.gz", "-C", $src, "Caravan-Big-0.01") == 0 or die;

my $app = cli(clean => 1);
$app->write_cpanfile("requires 'Caravan::Big', url => 'file://$dir.tar.gz';\n");
$app->run_ok("install");

my %env = $app->_env;
my $leftovers = sub { grep { -e } glob($app->dir . "/.local.tmp-* " . $app->dir . "/.local.old-*") };

# interrupt a rollout as soon as its temporary lib appears
my $caught = 0;
for my $try (1 .. 20) {
    my $pid = fork // die $!;
    if (!$pid) {
        @ENV{keys %env} = values %env;
        chdir $app->dir or die $!;
        open STDOUT, ">", "/dev/null";
        open STDERR, ">", "/dev/null";
        exec $caravan, "install", "--local" or die $!;
    }
    my $deadline = Time::HiRes::time() + 30;
    while (Time::HiRes::time() < $deadline) {
        if (-e $app->dir->child(".local.tmp-$pid")) {
            kill INT => $pid;
            last;
        }
        last if waitpid($pid, POSIX::WNOHANG()) != 0 and $pid = 0, 1;
        Time::HiRes::usleep(500);
    }
    if ($pid) {
        waitpid $pid, 0;
        if (($? & 127) == 2) {
            $caught = 1;
            last;
        }
    }
}
plan skip_all => "no rollout could be interrupted in time" unless $caught;

pass "a rollout was interrupted by SIGINT";
$app->run_ok("install", "--local");
is_deeply [map { Path::Tiny->new($_)->basename } $leftovers->()], [], "nothing of the interrupted rollout is left next to local/";
ok -e $app->dir->child("local/lib/perl5/Caravan/Big.pm"), "and local/ is rolled out";

done_testing;
