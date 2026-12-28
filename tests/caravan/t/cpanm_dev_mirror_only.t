# caravan lib install / look: --dev with a default index other than public CPAN
# (--default-index, CARAVAN_DEFAULT_INDEX) warns that it does nothing: developer releases are
# looked up on MetaCPAN, which that index replaces (cpanminus #340)
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli();
# an empty index: nothing is found, but the warning comes first
my $index = $app->dir->child('index');
$index->child('modules')->mkpath;
my $warning = qr/^! --dev has no effect with --default-index: developer releases are looked up on MetaCPAN/m;

$app->run('lib', 'install', '-n', '--dev', '--default-index', "file://$index", '-L', 'lib', 'Some::Module');
like $app->stderr, $warning, "caravan lib install";
$app->run('lib', 'look', '--dev', '--default-index', "file://$index", 'Some::Module');
like $app->stderr, $warning, "caravan lib look";
{
    local $ENV{CARAVAN_DEFAULT_INDEX} = "file://$index";
    $app->run('lib', 'install', '-n', '--dev', '-L', 'lib', 'Some::Module');
    like $app->stderr, $warning, "the default index from CARAVAN_DEFAULT_INDEX";
}
$app->run('lib', 'install', '-n', '-q', '--dev', '--default-index', "file://$index", '-L', 'lib', 'Some::Module');
unlike $app->stderr, qr/--dev/, "not with -q (errors only)";
$app->run('lib', 'install', '-n', '--default-index', "file://$index", '-L', 'lib', 'Some::Module');
unlike $app->stderr, qr/--dev/, "not without --dev";
$app->run('lib', 'install', '-n', '--dev', '-i', "file://$index", '-L', 'lib', 'Some::Module');
unlike $app->stderr, qr/--dev has no effect/, "nor with an index asked before CPAN";

done_testing;
