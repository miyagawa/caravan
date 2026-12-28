# caravan: two installs sharing CARAVAN_HOME that need the same dist build it once (PER-193). The
# first takes the dist's build lock in the artifact repository; the second waits for it
# (its status says so) and uses the artifact the first made, instead of building its own
# and replacing the first's under it.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use IO::Compress::Gzip qw(gzip $GzipError);
use Time::HiRes ();

my $caravan = Caravan::Test::caravan_bin();
my $app = cli(clean => 1);   # a fresh CARAVAN_HOME, shared by both installs
my $dir = $app->dir;
my $counter = $dir->child('configured');

# a darkpan with one dist whose Makefile.PL counts its runs, and takes its time
my $build = $dir->child('build/Caravan-Test-Counted-1');
$build->child('lib/Caravan/Test')->mkpath;
$build->child('Makefile.PL')->spew(<<'PL');
open my $fh, '>>', $ENV{CARAVAN_TEST_COUNTER} or die "$ENV{CARAVAN_TEST_COUNTER}: $!";
print $fh "$$\n";
close $fh;
sleep 3;
use ExtUtils::MakeMaker;
WriteMakefile(NAME => "Caravan::Test::Counted", VERSION_FROM => "lib/Caravan/Test/Counted.pm");
PL
$build->child('lib/Caravan/Test/Counted.pm')->spew(qq{package Caravan::Test::Counted;\nour \$VERSION = "1";\n1;\n});
my $pan = $dir->child('darkpan');
$pan->child('authors/id/L/LO/LOCAL')->mkpath;
system("tar", "-C", $dir->child('build'), "-czf", $pan->child('authors/id/L/LO/LOCAL/Caravan-Test-Counted-1.tar.gz'), "Caravan-Test-Counted-1") == 0 or die;
$pan->child('modules')->mkpath;
my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", "Caravan::Test::Counted", 1, "L/LO/LOCAL/Caravan-Test-Counted-1.tar.gz");
gzip \$text => $pan->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;

for my $p (qw(a b)) {
    $dir->child($p)->mkpath;
    $dir->child("$p/cpanfile")->spew("mirror 'file://$pan';\nrequires 'Caravan::Test::Counted';\n");
}

my %env = $app->_env;
sub start {
    my $p = shift;
    my $pid = fork // die "fork: $!";
    if (!$pid) {
        local @ENV{keys %env} = values %env;
        $ENV{CARAVAN_TEST_COUNTER} = "$counter";
        chdir $dir->child($p) or die $!;
        open STDOUT, '>', $dir->child("$p.out") or die $!;
        open STDERR, '>', $dir->child("$p.err") or die $!;
        exec $caravan, 'install', '-v' or die "exec: $!";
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
is scalar(@runs), 1, "Caravan-Test-Counted-1 was configured once";
like $dir->child('b.err')->slurp, qr/Waiting for another process building Caravan-Test-Counted-1/, "b waited for a's build";
like $dir->child('b.err')->slurp, qr/Using prebuilt Caravan-Test-Counted-1/, "b used a's artifact";
for my $p (qw(a b)) {
    $app->run_in_dir($p, "exec", "perl", "-MCaravan::Test::Counted", "-e", 'print $Caravan::Test::Counted::VERSION');
    is $app->stdout, "1", "$p has it";
}
my @lib = map { $_->children } grep { -d } map { $_->children } $dir->child('.state/caravan-home/builds')->children;
my @locks = grep { $_->basename =~ /\.lock\z/ } @lib;
is scalar(@locks), 0, "no lock file is left in the artifact repository" or diag "@locks";

done_testing;
