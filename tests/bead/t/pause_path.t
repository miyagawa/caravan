# bead: two authors' releases of the same dist and version are two archives. When
# cpanfile.snapshot or a cpanfile `dist` pin names BETA/Bead-Test-Twin-1.tar.gz, a build of
# ASTRA/Bead-Test-Twin-1.tar.gz already in the artifact repository isn't used for it: not with
# --frozen, with or without BETA's hash in cpanfile.snapshot.sha256 (a Carton snapshot has
# none), and not for the pin (PER-147).
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use Archive::Tar;
use Digest::SHA;
use IO::Compress::Gzip qw(gzip $GzipError);
use Path::Tiny ();

my $bead = Bead::Test::bead_bin();

my $mirror = Path::Tiny->tempdir;

# AUTHOR/Name-1.tar.gz whose module says which author's it is
my $release = sub {
    my($author, $name) = @_;
    (my $pkg = $name) =~ s/-/::/g;
    my $dir = $mirror->child('authors/id', substr($author, 0, 1), substr($author, 0, 2), $author);
    $dir->mkpath;
    my $tar = Archive::Tar->new;
    $tar->add_data("$name-1/Makefile.PL", qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$pkg", VERSION => "1");\n});
    (my $pm = "lib/$pkg.pm") =~ s{::}{/}g;
    $tar->add_data("$name-1/$pm", qq{package $pkg;\nour \$VERSION = "1";\nour \$AUTHOR = "$author";\n1;\n});
    my $file = $dir->child("$name-1.tar.gz");
    $tar->write("$file", COMPRESS_GZIP) or die $tar->error;
    return { pkg => $pkg, path => substr($author, 0, 1) . "/" . substr($author, 0, 2) . "/$author/$name-1.tar.gz", sha => Digest::SHA->new(256)->addfile("$file")->hexdigest };
};

# the mirror's 02packages: each package at that author's release
my $index = sub {
    my $rows = join "", map { sprintf "%-40s %s  %s\n", $_->{pkg}, 1, $_->{path} } @_;
    $mirror->child('modules')->mkpath;
    my $text = "File: 02packages.details.txt\nLine-Count: " . @_ . "\n\n$rows";
    gzip \$text => $mirror->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
};

my %astra = map { $_ => $release->('ASTRA', $_) } qw(Bead-Test-Twin Bead-Test-Carton Bead-Test-Pinned);
my %beta = map { $_ => $release->('BETA', $_) } qw(Bead-Test-Twin Bead-Test-Carton Bead-Test-Pinned);

my $author = sub {
    my($app, $pkg) = @_;
    $app->cmd_ok($bead, "exec", "--", "perl", "-M$pkg", "-e", "print \$${pkg}::AUTHOR");
    return $app->stdout;
};

# ASTRA's build in the artifact repository; then the snapshot moves to BETA's release
my $moved = sub {
    my($name) = @_;
    my $app = cli(clean => 1);
    $index->($astra{$name});
    $app->write_cpanfile("mirror 'file://$mirror';\nrequires '$astra{$name}{pkg}';\n");
    $app->cmd_ok($bead, "install");
    is $author->($app, $astra{$name}{pkg}), "ASTRA";
    $index->($beta{$name});
    my $snap = $app->dir->child('cpanfile.snapshot');
    $snap->spew($snap->slurp =~ s{A/AS/ASTRA/}{B/BE/BETA/}gr);
    return $app;
};

subtest 'frozen, with the snapshot.sha256' => sub {
    my $app = $moved->('Bead-Test-Twin');
    $app->dir->child('cpanfile.snapshot.sha256')->spew("$beta{'Bead-Test-Twin'}{sha}  $beta{'Bead-Test-Twin'}{path}\n");
    $app->cmd_ok($bead, "install", "--frozen");
    is $author->($app, $beta{'Bead-Test-Twin'}{pkg}), "BETA", "the snapshot's author's release is built";
};

subtest 'frozen, a Carton snapshot (no snapshot.sha256)' => sub {
    my $app = $moved->('Bead-Test-Carton');
    $app->dir->child('cpanfile.snapshot.sha256')->remove;
    # the mirror is an index ahead of CPAN: an archive could come from either, and without
    # the hashes --frozen can't tell (PER-239)
    $app->cmd($bead, "install", "--frozen");
    isnt $app->exit_code, 0, "two indexes: the hashes are needed";
    like $app->stderr, qr/There's no \S+cpanfile\.snapshot\.sha256, and with --frozen an install from more than one package index needs it/ or diag $app->stderr;
    # the mirror as the default index, which replaces CPAN: one index, the snapshot says which release
    $app->write_file('bead.toml', qq{[[index]]\nname = "pan"\nurl = "file://$mirror"\ndefault = true\n});
    $app->cmd_ok($bead, "install", "--frozen");
    is $author->($app, $beta{'Bead-Test-Carton'}{pkg}), "BETA";
};

subtest 'a dist pin keeps its author' => sub {
    my $app = cli(clean => 1);
    my($a, $b) = ($astra{'Bead-Test-Pinned'}, $beta{'Bead-Test-Pinned'});
    $index->($a);
    $app->write_cpanfile("mirror 'file://$mirror';\nrequires '$a->{pkg}';\n");
    $app->cmd_ok($bead, "install");
    is $author->($app, $a->{pkg}), "ASTRA";
    $app->write_cpanfile("mirror 'file://$mirror';\nrequires '$b->{pkg}', dist => 'BETA/Bead-Test-Pinned-1.tar.gz';\n");
    $app->cmd_ok($bead, "install");
    is $author->($app, $b->{pkg}), "BETA", "the pinned author's release, not the build of ASTRA's";
    like $app->dir->child('cpanfile.snapshot')->slurp, qr{pathname: B/BE/BETA/Bead-Test-Pinned-1\.tar\.gz};
};

done_testing;
