# caravan: a dist in a directory with a non-ASCII name installs (its name was cut at a byte that
# isn't a char boundary, a panic), and a task that panics fails its module and wakes the tasks
# waiting on it, so caravan exits with an error instead of hanging (PER-163).
use strict;
use utf8;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $caravan = Caravan::Test::caravan_bin();
my $app = cli();
my $dir = $app->dir;

my $dist = sub {
    my($path, $name) = @_;
    my $d = $dir->child($path);
    $d->child("lib")->mkpath;
    $d->child("lib/$name.pm")->spew("package $name;\nour \$VERSION = '0.01';\n1;\n");
    $d->child("Makefile.PL")->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$name", VERSION_FROM => "lib/$name.pm");\n});
};
my $accented = "a\x{e9}\x{e9}\x{e9}";
utf8::encode(my $accented_bytes = $accented);
$dist->($accented_bytes, "Accented");
$dist->("plain", "Plain");

# a hang ends with SIGALRM (exit 142)
my @limit = ($^X, "-e", 'alarm 120; exec @ARGV or die $!');

$app->cmd(@limit, $caravan, "lib", "install", "-L", "lib", "./$accented_bytes", "./$accented_bytes");
is $app->exit_code, 0, "a non-ASCII path installs" or diag $app->stderr;
ok -e $dir->child("lib/lib/perl5/Accented.pm"), "Accented.pm installed";

{
    local $ENV{CARAVAN_TEST_PANIC_INSTALL} = "./plain";
    $app->cmd(@limit, $caravan, "lib", "install", "-L", "lib2", "./plain", "./plain");
}
isnt $app->exit_code, 0, "a panicking task fails the install";
isnt $app->exit_code, 142, "and the task waiting on it doesn't hang";
like $app->stderr, qr/caravan panicked/, "the failure says so" or diag $app->stderr;

# a panic outside a step (in what's done between them) loses its task: the run ends with
# an error rather than waiting for it
{
    local $ENV{CARAVAN_TEST_PANIC_DONE} = "./plain";
    $app->cmd(@limit, $caravan, "lib", "install", "-L", "lib3", "./plain", "./plain");
}
isnt $app->exit_code, 0, "a panic between a task's steps fails the install";
isnt $app->exit_code, 142, "and the run doesn't hang";
like $app->stderr, qr/Installing \.\/plain failed: caravan panicked between its steps/, "the failure says so" or diag $app->stderr;

# each of these panics after its fetch, an I/O step: more of them than there are I/O slots
# (16), so a slot that isn't given back leaves the last waiting for good
my @bad = map { "Bad$_-0.01.tar.gz" } 1..20;
$dir->child($_)->spew("not a tarball\n") for @bad;
{
    local $ENV{CARAVAN_TEST_PANIC_DONE} = "*";
    $app->cmd(@limit, $caravan, "lib", "install", "-L", "lib4", map "./$_", @bad);
}
isnt $app->exit_code, 0, "panics after I/O steps fail the install";
isnt $app->exit_code, 142, "and the run doesn't hang: each gives its I/O slot back";
is((() = $app->stderr =~ /^! Installing \S+ failed: caravan panicked between its steps/mg), scalar @bad, "each one panicked") or diag $app->stderr;

done_testing;
