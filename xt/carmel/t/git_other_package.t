# bead: a cpanfile git pin covers the dist's other packages too. A dependency on one of
# them (as XML-LibXML needs XML::SAX::DocumentLocator, with XML::SAX pinned) uses the pinned
# build: the mirror's release isn't built as well, and the snapshot and a rollout have
# the pinned code (PER-122).
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';
use Archive::Tar;
use IO::Compress::Gzip qw(gzip $GzipError);

plan skip_all => "bead only" unless Bead::XT::is_bead();
plan skip_all => "no git" unless `git --version` =~ /git/;

my $app = cli();

# Bead-XT-Gp-1: Bead::XT::Gp and Bead::XT::Gp::Extra, on the mirror as released, and in a
# git repo where both say "git"
sub gp_files {
    my $from = shift;
    return (
        'Makefile.PL' => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::XT::Gp", VERSION => "1");\n},
        'lib/Bead/XT/Gp.pm' => qq{package Bead::XT::Gp;\nour \$VERSION = "1";\nour \$FROM = "$from";\n1;\n},
        'lib/Bead/XT/Gp/Extra.pm' => qq{package Bead::XT::Gp::Extra;\nour \$VERSION = "1";\nour \$FROM = "$from";\n1;\n},
    );
}
my %user = (
    'Makefile.PL' => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::XT::GpUser", VERSION => "1", PREREQ_PM => { "Bead::XT::Gp::Extra" => 0 });\n},
    'lib/Bead/XT/GpUser.pm' => qq{package Bead::XT::GpUser;\nuse Bead::XT::Gp::Extra;\nour \$VERSION = "1";\n1;\n},
);

my $mirror = $app->dir->child('mirror');
my $authors = $mirror->child('authors/id/L/LO/LOCAL');
$authors->mkpath;
for ([ 'Bead-XT-Gp-1', { gp_files("mirror") } ], [ 'Bead-XT-GpUser-1', \%user ]) {
    my ($name, $files) = @$_;
    my $tar = Archive::Tar->new;
    $tar->add_data("$name/$_", $files->{$_}) for sort keys %$files;
    $tar->write($authors->child("$name.tar.gz")->stringify, COMPRESS_GZIP) or die $tar->error;
}
my @rows = (
    [ 'Bead::XT::Gp', 1, 'L/LO/LOCAL/Bead-XT-Gp-1.tar.gz' ],
    [ 'Bead::XT::Gp::Extra', 1, 'L/LO/LOCAL/Bead-XT-Gp-1.tar.gz' ],
    [ 'Bead::XT::GpUser', 1, 'L/LO/LOCAL/Bead-XT-GpUser-1.tar.gz' ],
);
my $index = "File: 02packages.details.txt\nLine-Count: " . @rows . "\n\n" . join("", map { sprintf "%-40s %s  %s\n", @$_ } @rows);
$mirror->child('modules')->mkpath;
gzip \$index => $mirror->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;

my $repo = $app->dir->child('Bead-XT-Gp.git');
my %git = gp_files("git");
for (keys %git) { $repo->child($_)->parent->mkpath; $repo->child($_)->spew($git{$_}) }
my @git = ("git", "-C", "$repo", "-c", "user.name=t", "-c", "user.email=t\@t");
system(@git, "init", "-q") == 0 && system(@git, "add", "-A") == 0 && system(@git, "commit", "-qm", "one") == 0 or die;

$app->write_cpanfile(<<"EOF");
mirror 'file://$mirror';
requires 'Bead::XT::Gp', git => 'file://$repo';
requires 'Bead::XT::GpUser';
EOF
$app->run_ok("install");
unlike $app->dir->child("cpanfile.snapshot")->slurp, qr{LOCAL/Bead-XT-Gp-1}, "the snapshot doesn't name the mirror's release";

$app->run_ok("exec", "perl", "-MBead::XT::GpUser", "-e", 'print "$Bead::XT::Gp::Extra::FROM\n"');
is $app->stdout, "git\n", "bead exec loads the pinned build";

$app->run_ok("rollout");
like $app->dir->child('local/lib/perl5/Bead/XT/Gp/Extra.pm')->slurp, qr/FROM = "git"/, "rollout copies the pinned build";

done_testing;
