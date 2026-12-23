# copper: an XS module linked against an Alien's shared library keeps working when its
# rollout moves away from the store (Carmel #61): the library path is rewritten to
# @loader_path and the library is rolled out with it, though HTML::T5 needs
# Alien::TidyHTML5 only at configure time.
use strict;
use Test::More;
use Copper::XT;
use Copper::XT::CLI 'carmel';

plan skip_all => "copper only" unless Copper::XT::is_copper();
plan skip_all => "macOS only (\@loader_path)" unless $^O eq 'darwin';
plan skip_all => "needs cmake to build tidy-html5" unless grep { -x "$_/cmake" } split /:/, $ENV{PATH};

my $app = cli();
$app->write_cpanfile("requires 'HTML::T5';\n");
$app->run_ok("install");
$app->run_ok("rollout");

my ($bundle) = grep /T5\.bundle$/, map { chomp; $_ } `find @{[ $app->dir ]}/local -name T5.bundle`;
ok $bundle, "rolled out T5.bundle";
my $cmds = `otool -l $bundle`;
like $cmds, qr{path \@loader_path/}, "rpath is relative";
unlike $cmds, qr{path .*/builds/}, "no rpath into the store";

my $elsewhere = Path::Tiny->tempdir;
system("cp", "-R", $app->dir->child('local')->stringify, "$elsewhere/") == 0 or die;
my $out = `$^X -I$elsewhere/local/lib/perl5 -MHTML::T5 -e 'print "ok"' 2>&1`;
is $out, "ok", "loads from a copy of local/";

done_testing;
