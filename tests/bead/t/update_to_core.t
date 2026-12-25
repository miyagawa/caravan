# bead: `bead update Foo@V`, when core's Foo is V, drops the snapshot's pin of Foo: the run
# leaves Foo to core, and nothing needs the old pin any more (PER-190). An exact version that
# is a developer release is used, as cpanm and Carmel do, and bead says so when
# a run brings it into the snapshot (update, add, install), not on every run.
# The releases come from a darkpan: Text::Abbrev, core in every perl, at a newer version
# than core's and at core's own, and a dist that requires it.
use strict;
use Module::CoreList ();
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use IO::Compress::Gzip qw(gzip $GzipError);

my $bead = Bead::Test::bead_bin();
my $core = $Module::CoreList::version{$]}{'Text::Abbrev'};
plan skip_all => "Text::Abbrev isn't core in this perl" unless defined $core;

my $app = cli(clean => 1);
my $dir = $app->dir;
my $snapshot = sub { $dir->child('cpanfile.snapshot')->slurp };
local $ENV{BEAD_NO_AUDIT} = 1;

# a release of $module at $version in the darkpan; the index lists the releases given
sub release {
    my ($name, $module, $version, $prereqs) = @_;
    my $build = $dir->child("build/$name");
    (my $path = "lib/$module.pm") =~ s{::}{/}g;
    $build->child($path)->parent->mkpath;
    my $req = join ', ', map "'$_'", @{ $prereqs || [] };
    $build->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$module", VERSION_FROM => "$path", PREREQ_PM => { $req });\n});
    $build->child($path)->spew(qq{package $module;\nour \$VERSION = "$version";\n1;\n});
    my $authors = $dir->child('darkpan/authors/id/L/LO/LOCAL');
    $authors->mkpath;
    system("tar", "-C", $dir->child('build'), "-czf", $authors->child("$name.tar.gz"), $name) == 0 or die;
}
sub index_of {
    my $text = "File: 02packages.details.txt\nLine-Count: " . @_ . "\n\n" . join '', map { sprintf("%-40s %s  %s\n", @$_[0, 1], "L/LO/LOCAL/$$_[2].tar.gz") } @_;
    $dir->child('darkpan/modules')->mkpath;
    gzip \$text => $dir->child('darkpan/modules/02packages.details.txt.gz')->stringify or die $GzipError;
}
release("Text-Abbrev-9", 'Text::Abbrev', 9);
release("Text-Abbrev-$core", 'Text::Abbrev', $core);
release("Bead-Test-Dev-1", 'Bead::Test::Dev', 1);
release("Bead-Test-Dev-2-TRIAL", 'Bead::Test::Dev', 2);
# and a dist that requires it too
release("Bead-Test-User-1", 'Bead::Test::User', 1, ['Text::Abbrev' => 0]);
my @rest = (['Bead::Test::Dev', 1, 'Bead-Test-Dev-1'], ['Bead::Test::User', 1, 'Bead-Test-User-1']);
index_of(['Text::Abbrev', 9, 'Text-Abbrev-9'], @rest);

$app->write_cpanfile("mirror 'file:darkpan';\nrequires 'Text::Abbrev';\nrequires 'Bead::Test::Dev';\nrequires 'Bead::Test::User';\n");
$app->cmd_ok($bead, "install");
unlike $snapshot->(), qr/Text-Abbrev/, "install leaves it to core";

$app->cmd_ok($bead, "update", "Text::Abbrev");
like $snapshot->(), qr/^  Text-Abbrev-9$/m, "naming it pins the darkpan's 9";

# core's version is the darkpan's latest now, so @$core is found there
index_of(['Text::Abbrev', $core, "Text-Abbrev-$core"], @rest);
$app->cmd_ok($bead, "update", "Text::Abbrev\@$core");
unlike $snapshot->(), qr/Text-Abbrev/, "\@$core is core's: the pin of 9 goes, though Bead-Test-User requires it";
like $snapshot->(), qr/^  Bead-Test-Dev-1$/m, "the other pin stays";

# the TRIAL, which the snapshot doesn't pin yet: each run below starts from Bead-Test-Dev-1
my @files = map $dir->child($_), qw(cpanfile cpanfile.snapshot cpanfile.snapshot.sha256);
my @saved = map { -e $_ ? scalar $_->slurp : undef } @files;
my $restore = sub { for my $i (0..$#files) { defined $saved[$i] ? $files[$i]->spew($saved[$i]) : $files[$i]->remove } };
index_of(['Text::Abbrev', $core, "Text-Abbrev-$core"], ['Bead::Test::Dev', 2, 'Bead-Test-Dev-2-TRIAL'], $rest[1]);
my $note = qr/^Bead::Test::Dev 2 is a developer release: using Bead-Test-Dev-2-TRIAL$/m;

$app->cmd_ok($bead, "update", 'Bead::Test::Dev@2');
like $app->stderr, $note, "update to an exact version that's a TRIAL says so";
is scalar(() = $app->stderr =~ /$note/g), 1, "once";
like $snapshot->(), qr/^  Bead-Test-Dev-2-TRIAL$/m, "and uses it";
$app->cmd_ok($bead, "update", 'Bead::Test::Dev@2');
unlike $app->stderr, qr/developer release/, "already pinned: no note";

# bead add Foo@V writes `== V`, which picks the TRIAL too; -q leaves the note out
$restore->();
$app->cmd_ok($bead, "add", "-q", 'Bead::Test::Dev@2');
unlike $app->stderr, qr/developer release/, "add -q: no note";
like $dir->child('cpanfile')->slurp, qr/^requires 'Bead::Test::Dev', '== 2';$/m, "add writes == 2";
$restore->();
$app->cmd_ok($bead, "add", 'Bead::Test::Dev@2');
like $app->stderr, $note, "add: an exact version that's a TRIAL says so";
is scalar(() = $app->stderr =~ /$note/g), 1, "once";

# an install that changes nothing doesn't repeat it
$app->cmd_ok($bead, "install");
unlike $app->stderr, qr/developer release/, "a no-op install: no note";

# the front ends stay silent, as cpanm and Carmel do
$restore->();
$dir->child('cpanfile')->spew($dir->child('cpanfile')->slurp =~ s/^requires 'Bead::Test::Dev';$/requires 'Bead::Test::Dev', '== 2';/mr);
$app->cmd_ok($bead, "carmel", "install");
unlike $app->stderr . $app->stdout, qr/developer release/, "bead carmel install: no note";
like $snapshot->(), qr/^  Bead-Test-Dev-2-TRIAL$/m, "though it uses it";

done_testing;
