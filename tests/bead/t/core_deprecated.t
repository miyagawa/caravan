# bead: a deprecated core module (Module::CoreList::is_deprecated) leaves core in a later
# perl, so core doesn't satisfy it: the engine installs it from CPAN, the snapshot pins it,
# and `bead exec` loads the project's copy (PER-35's one core rule). This perl marks none as
# deprecated, so the test loads a module through PERL5OPT that makes its Module::CoreList
# call Text::Abbrev (core, and Text-Abbrev-1.02 on CPAN at core's version) deprecated.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use Config;
use Path::Tiny ();

my $bead = Bead::Test::bead_bin();

require Text::Abbrev;
plan skip_all => "Text::Abbrev isn't in this perl's own lib"
  unless $INC{"Text/Abbrev.pm"} =~ /^\Q$Config{privlibexp}\E/;

my $wrap = Path::Tiny->tempdir;
$wrap->child("lib")->mkpath;
$wrap->child("lib/BeadTestDeprecate.pm")->spew(<<'PM');
package BeadTestDeprecate;
require Module::CoreList;
no warnings 'redefine';
my $orig = \&Module::CoreList::is_deprecated;
*Module::CoreList::is_deprecated = sub { return 1 if $_[0] eq 'Text::Abbrev'; goto &$orig };
1;
PM
local $ENV{PERL5OPT} = "-I$wrap/lib -MBeadTestDeprecate";

# a cache of its own: bead caches each perl's Module::CoreList answers
my $app = cli(clean => 1);
$app->write_cpanfile("requires 'Text::Abbrev';\n");
$app->cmd_ok($bead, "install");
like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Text-Abbrev-1\.02$/m, "the snapshot pins it";

$app->cmd_ok($bead, "exec", "perl", "-MText::Abbrev", "-e", 'print $INC{"Text/Abbrev.pm"}');
unlike $app->stdout, qr/^\Q$Config{privlibexp}\E/, "exec loads the project's copy, not core's" or diag $app->stdout;
like $app->stdout, qr/Text\/Abbrev\.pm$/;

# --frozen installs it from the snapshot
$app->cmd_ok($bead, "install", "--frozen");

done_testing;
