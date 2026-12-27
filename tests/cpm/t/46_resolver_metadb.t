# cpm install --resolver metadb,URI,MIRROR: the CPAN MetaDB at URI is asked for the module,
# and the release it names is downloaded from MIRROR, not from the default cpanmetadb or
# the default mirror. With one argument it's the mirror, and the MetaDB is the default one.
use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);
use Test::More;
use Bead::Test::Cpm;
use Archive::Tar;
use IO::Socket::INET;
use Path::Tiny;

# a directory over http, each request's path appended to $log
sub serve ($root, $log) {
    my $server = IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => 0, Listen => 5, ReuseAddr => 1) or die $!;
    my $port = $server->sockport;
    my $pid = fork // die $!;
    if (!$pid) {
        while (my $c = $server->accept) {
            my $req = <$c> // next;
            while (my $l = <$c>) {
                last if $l =~ /^\r?\n$/;
            }
            my ($path) = $req =~ m{^\w+ (\S+)};
            $log->append("$path\n");
            my $f = $root->child($path);
            if (-f $f) {
                my $body = $f->slurp_raw;
                print $c "HTTP/1.0 200 OK\r\nContent-Length: " . length($body) . "\r\nConnection: close\r\n\r\n$body";
            } else {
                print $c "HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            }
            close $c;
        }
        exit 0;
    }
    ($port, $pid);
}

# a cache of this test's own, so that nothing it installs was built before: every
# release is downloaded
local $ENV{BEAD_CACHE_DIR} = Path::Tiny->tempdir;

# a module no public index has: only this MetaDB knows it, only this mirror has it
my $distfile = "L/LO/LOCAL/Bead-Test-OnMetaDB-1.5.tar.gz";
my $db = Path::Tiny->tempdir;
$db->child("v1.0/package")->mkpath;
$db->child("v1.0/package/Bead::Test::OnMetaDB")->spew(<<"___");
---
distfile: $distfile
version: 1.5
provides:
  Bead::Test::OnMetaDB: 1.5
___
$db->child("v1.0/history")->mkpath;
(my $older = $distfile) =~ s/1\.5/1.4/;
$db->child("v1.0/history/Bead::Test::OnMetaDB")->spew("Bead::Test::OnMetaDB 1.4 $older\nBead::Test::OnMetaDB 1.5 $distfile\n");

my $mirror = Path::Tiny->tempdir;
for my $v ("1.4", "1.5") {
    my $tar = Archive::Tar->new;
    $tar->add_data("Bead-Test-OnMetaDB-$v/Makefile.PL", qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::OnMetaDB", VERSION => "$v");\n});
    $tar->add_data("Bead-Test-OnMetaDB-$v/lib/Bead/Test/OnMetaDB.pm", qq{package Bead::Test::OnMetaDB;\nour \$VERSION = "$v";\n1;\n});
    my $archive = $mirror->child("authors/id/L/LO/LOCAL/Bead-Test-OnMetaDB-$v.tar.gz");
    $archive->parent->mkpath;
    $tar->write("$archive", COMPRESS_GZIP) or die $tar->error;
}

my ($db_log, $mirror_log) = (Path::Tiny->tempfile, Path::Tiny->tempfile);
my ($db_port, $db_pid) = serve($db, $db_log);
my ($mirror_port, $mirror_pid) = serve($mirror, $mirror_log);
END { kill 'TERM', grep defined, $db_pid, $mirror_pid }
my ($uri, $from) = ("http://127.0.0.1:$db_port/v1.0/", "http://127.0.0.1:$mirror_port/");

subtest 'metadb,URI,MIRROR' => sub () {
    my $r = cpm_install "-v", "--no-default-resolvers", "--resolver", "metadb,$uri,$from", "Bead::Test::OnMetaDB";
    is $r->exit, 0, "found and installed" or diag $r->err;
    ok $r->installed_like(qr/^Bead-Test-OnMetaDB-1\.5$/);
    like $r->err, qr/DONE resolve.*Bead::Test::OnMetaDB -> Bead-Test-OnMetaDB-1\.5 \(from MetaDB\)/;
    ok -f $r->local . "/lib/perl5/Bead/Test/OnMetaDB.pm", "the module is in the lib";
    is_deeply [$db_log->lines({ chomp => 1 })], ["/v1.0/package/Bead::Test::OnMetaDB"], "the MetaDB at URI was asked";
    is_deeply [$mirror_log->lines({ chomp => 1 })], ["/authors/id/$distfile"], "the release came from MIRROR";
};

subtest 'a version range reads the history at URI' => sub () {
    $_->spew("") for $db_log, $mirror_log;
    my $r = cpm_install "--no-default-resolvers", "--resolver", "metadb,$uri,$from", "Bead::Test::OnMetaDB~<1.5";
    is $r->exit, 0 or diag $r->err;
    ok $r->installed_like(qr/^Bead-Test-OnMetaDB-1\.4$/), "the newest release in the range";
    is_deeply [$db_log->lines({ chomp => 1 })], ["/v1.0/history/Bead::Test::OnMetaDB"];
    is_deeply [$mirror_log->lines({ chomp => 1 })], ["/authors/id/$older"], "an older release comes from MIRROR too";
};

subtest 'the URI without its last slash, and a mirror directory' => sub () {
    $_->spew("") for $db_log, $mirror_log;
    (my $bare = $uri) =~ s{/$}{};
    my $r = cpm_install "--no-default-resolvers", "--resolver", "MetaDB,$bare,$mirror", "Bead::Test::OnMetaDB";
    is $r->exit, 0 or diag $r->err;
    ok $r->installed_like(qr/^Bead-Test-OnMetaDB-1\.5$/);
    is_deeply [$db_log->lines({ chomp => 1 })], ["/v1.0/package/Bead::Test::OnMetaDB"];
    is $mirror_log->slurp, "", "read from the directory, not over http";
};

subtest 'metadb,MIRROR' => sub () {
    $_->spew("") for $db_log, $mirror_log;
    # the default MetaDB doesn't know the module: the given mirror isn't a MetaDB URI
    my $r = cpm_install "--no-default-resolvers", "--resolver", "metadb,$from", "Bead::Test::OnMetaDB";
    isnt $r->exit, 0, "one argument is the mirror: the default MetaDB is asked";
    is $db_log->slurp . $mirror_log->slurp, "", "neither server was asked for anything";

    $r = cpm_install "--no-default-resolvers", "--resolver", "metadb,0,$from", "Bead::Test::OnMetaDB";
    isnt $r->exit, 0, "a URI of 0 is the default MetaDB too";
    is $db_log->slurp . $mirror_log->slurp, "", "neither server was asked for anything";
};

subtest 'the mirror is the only place a release comes from' => sub () {
    # the default MetaDB knows common::sense, and the given mirror hasn't got it: no other
    # mirror stands in, not --mirror either
    for my $args (["--resolver", "metadb,$from", "--mirror", "https://cpan.metacpan.org/"], ["--resolver", "metadb", "--mirror", $from]) {
        $mirror_log->spew("");
        my $r = cpm_install "--no-default-resolvers", @$args, "common::sense";
        isnt $r->exit, 0, "@$args: the install fails";
        ok !$r->installed_like(qr/^common-sense-/), "nothing is installed";
        my @asked = $mirror_log->lines({ chomp => 1 });
        ok @asked && !grep(!m{^/authors/id/M/ML/MLEHMANN/common-sense-[\d.]+\.tar\.gz$}, @asked), "the mirror was asked for the release, and for nothing else" or diag explain \@asked;
    }
};

subtest 'why a lookup failed' => sub () {
    my @resolver = ("--no-default-resolvers", "--resolver", "metadb,$uri,$from");
    my $r = cpm_install @resolver, "Bead::Test::NotOnMetaDB";
    isnt $r->exit, 0;
    like $r->log, qr{MetaDB, 404 Not Found, \Q${uri}package/Bead::Test::NotOnMetaDB\E$}m, "no such package";

    $r = cpm_install @resolver, "Bead::Test::OnMetaDB~<1.0";
    isnt $r->exit, 0;
    like $r->log, qr{MetaDB, found versions 1\.5,1\.4, but they do not satisfy < ?1\.0, \Q${uri}history/Bead::Test::OnMetaDB\E$}m, "no release in the range";

    $r = cpm_install @resolver, "Bead::Test::OnMetaDB~2";
    isnt $r->exit, 0;
    like $r->log, qr{MetaDB, found version 1\.5, but it does not satisfy 2, \Q${uri}package/Bead::Test::OnMetaDB\E$}m, "the latest is too old";
};

subtest 'a mirror that is not a directory' => sub () {
    my $r = cpm_install "--resolver", "metadb,$uri,/no/such/mirror", "Bead::Test::OnMetaDB";
    is $r->exit >> 8, 2, "exit status: ENOENT, as perl's die gives it";
    is $r->err, "/no/such/mirror/: No such directory.\n", "cpm's message, and nothing else";

    my $file = Path::Tiny->tempfile;
    $r = cpm_install "--resolver", "metadb,$file", "Bead::Test::OnMetaDB";
    is $r->exit >> 8, 20, "a file: ENOTDIR";
    is $r->err, "$file/: No such directory.\n";
};

done_testing;
