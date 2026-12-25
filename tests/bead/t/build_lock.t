# bead: two installs sharing BEAD_HOME that need the same dist build it once (PER-193). The
# first takes the dist's build lock in the artifact repository; the second waits for it
# (its status says so) and uses the artifact the first made, instead of building its own
# and replacing the first's under it.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use IO::Compress::Gzip qw(gzip $GzipError);
use Time::HiRes ();

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);   # a fresh BEAD_HOME, shared by both installs
my $dir = $app->dir;
my $counter = $dir->child('configured');

# a darkpan with one dist whose Makefile.PL counts its runs, and takes its time
my $build = $dir->child('build/Bead-Test-Counted-1');
$build->child('lib/Bead/Test')->mkpath;
$build->child('Makefile.PL')->spew(<<'PL');
open my $fh, '>>', $ENV{BEAD_TEST_COUNTER} or die "$ENV{BEAD_TEST_COUNTER}: $!";
print $fh "$$\n";
close $fh;
sleep 3;
use ExtUtils::MakeMaker;
WriteMakefile(NAME => "Bead::Test::Counted", VERSION_FROM => "lib/Bead/Test/Counted.pm");
PL
$build->child('lib/Bead/Test/Counted.pm')->spew(qq{package Bead::Test::Counted;\nour \$VERSION = "1";\n1;\n});
my $pan = $dir->child('darkpan');
$pan->child('authors/id/L/LO/LOCAL')->mkpath;
system("tar", "-C", $dir->child('build'), "-czf", $pan->child('authors/id/L/LO/LOCAL/Bead-Test-Counted-1.tar.gz'), "Bead-Test-Counted-1") == 0 or die;
$pan->child('modules')->mkpath;
my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", "Bead::Test::Counted", 1, "L/LO/LOCAL/Bead-Test-Counted-1.tar.gz");
gzip \$text => $pan->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;

for my $p (qw(a b)) {
    $dir->child($p)->mkpath;
    $dir->child("$p/cpanfile")->spew("mirror 'file://$pan';\nrequires 'Bead::Test::Counted';\n");
}

my %env = $app->_env;
sub start {
    my $p = shift;
    my $pid = fork // die "fork: $!";
    if (!$pid) {
        local @ENV{keys %env} = values %env;
        $ENV{BEAD_TEST_COUNTER} = "$counter";
        chdir $dir->child($p) or die $!;
        open STDOUT, '>', $dir->child("$p.out") or die $!;
        open STDERR, '>', $dir->child("$p.err") or die $!;
        exec $bead, 'install', '-v' or die "exec: $!";
    }
    $pid;
}

my $a = start('a');
# b starts while a configures (holding the lock)
for (1 .. 300) { last if -s $counter; Time::HiRes::sleep(0.1) }
ok -s $counter, "a is configuring";
my $b = start('b');
waitpid $a, 0;
is $?, 0, "a installed" or diag $dir->child('a.err')->slurp;
waitpid $b, 0;
is $?, 0, "b installed" or diag $dir->child('b.err')->slurp;

my @runs = $counter->lines;
is scalar(@runs), 1, "Bead-Test-Counted-1 was configured once";
like $dir->child('b.err')->slurp, qr/Waiting for another process building Bead-Test-Counted-1/, "b waited for a's build";
like $dir->child('b.err')->slurp, qr/Using prebuilt Bead-Test-Counted-1/, "b used a's artifact";
for my $p (qw(a b)) {
    $app->cmd_in_dir($p, $bead, "exec", "perl", "-MBead::Test::Counted", "-e", 'print $Bead::Test::Counted::VERSION');
    is $app->stdout, "1", "$p has it";
}
my @lib = map { $_->children } grep { -d } map { $_->children } $dir->child('.state/bead-home/builds')->children;
my @locks = grep { $_->basename =~ /\.lock\z/ } @lib;
is scalar(@locks), 0, "no lock file is left in the artifact repository" or diag "@locks";

done_testing;
